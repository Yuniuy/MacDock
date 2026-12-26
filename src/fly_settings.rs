//! MacDock Settings: every setting in one floating window, applied as it changes.
//!
//! The window keeps its own copy of the config for drawing and sends each change to the app as
//! `Ev::Settings`; the app writes it into the dock's config (the one that gets saved) and redoes what
//! depends on it. Menu bar, desktop widgets, the Alt+Tab switcher and the Claude login option are set up at
//! start, so changing them lights up "Restart MacDock". Close / minimize / full screen are macOS traffic
//! lights; the title row drags the window.

use crate::config::{self, Config};
use crate::flyout::{white, Cmd, Content, Ui, ACCENT};
use crate::i18n::{t, LANGUAGES};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyMenu, SetMenuInfo, TrackPopupMenu, MENUINFO, MIM_MAXHEIGHT, TPM_BOTTOMALIGN, MF_CHECKED, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD};
use crate::{push, Ev};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Stage,
    StageSidebar,
    StageIconsOnly,
    IconSize,
    Magnify,
    AutoHide,
    HideMaximized,
    Recents,
    WindowFan,
    Downloads,
    Batteries,
    Tiles,
    Badges,
    HideTaskbar,
    MenuBar,
    Widgets,
    Switcher,
    ThisScreen,
    PerWindow,
    UpdateCheck,
    WindowsLogo, GlassStyle, Transmission, Blur, Refraction, Highlight, Glow,
    RightDesktop,RightOverview,RightSnip,RightLock,
    DockStatus,
    WinSpotlight,
    /// Alt+Space opens Spotlight (main.rs registers the hotkey)
    SpotlightHotkey,
    BatteryPct,
    SecondaryDocks,
    AiUsage,
    ClaudeOAuth,
    TrayIcons,
    Genie,
    GenieMs,
    MagnifySpeed,
    HideDelay,
    HideSpeed,
    ReduceMotion,
    LiveGlass,
    LaunchBounce,
    BounceUntilOpened,
    /// index into config::TINTS
    DockTint,
    /// index into config::TINT_COLORS
    DockTintColor,
    DockTintStrength,
    /// the gap between the dock and the screen edge it sits on, in DIPs
    DockGap,
    /// 0 left, 1 bottom, 2 right
    DockPosition,
    /// 0 auto, 1 English, 2 Indonesian, 3 Simplified Chinese
    Language,
    InterfaceFont,
    /// 0 the Apps window, 1 the classic full-screen Launchpad
    LaunchpadStyle,
    /// 0 auto (December), 1 on, 2 off
    Seasonal,
    Snow,
    /// the menu bar goes solid while a maximized window is under it
    MenuBarSolid,
    DockHidden,
    /// 0 the fan of cards, 1 the picker (live previews)
    WindowPreview,
    WindowDots,
    ClickCycles,
    MenuBarFullscreen,
    /// Alt+` cycles through an app's windows while the switcher is on
    AltBacktick,
}

use crate::dock::quick::editor::{self,Edit,Editor};
pub enum Change {
    Quick(Edit,HWND,(i32,i32)),
    /// a switch (value 0/1), a slider value or a choice; `done` is false while a slider is still being dragged
    Set(Key, f64, bool),
    ResetAnimations,
    /// every setting in this window back to its default (pinned apps, icons and widget layout stay)
    ResetAll,
    Restart,
    OpenConfig,
    ImportPins,
    Open,
    /// the Edit Widgets window, with this tile picked (usize::MAX: none)
    EditWidgets(usize),
}

const STYLES: [&str; 2] = ["apps", "classic"];
const STYLE_NAMES: [&str; 2] = ["Apps window", "Full screen"];
pub const EFFECTS: [&str; 4] = ["weather", "rain", "snow", "off"];
pub const EFFECT_NAMES: [&str; 4] = ["Weather sync", "Always rain", "Always snow", "Off"];
const SEASONS: [&str; 3] = ["auto", "on", "off"];
const SEASON_NAMES: [&str; 3] = ["December", "On", "Off"];
const PREVIEWS: [&str; 2] = ["fan", "picker"];
const PREVIEW_NAMES: [&str; 2] = ["Fan", "Previews"];
const POS_NAMES: [&str; 3] = ["Left", "Bottom", "Right"];
/// the choice rows, in the order their option ids are numbered (ID_CHOICE + 10 * row + option)
const MATERIALS:[[u8;5];5]=[[50;5],[78,27,65,48,45],[26,86,25,35,30],[68,34,78,82,70],[46,45,10,12,8]];
const OPTICS:[Key;5]=[Key::Transmission,Key::Blur,Key::Refraction,Key::Highlight,Key::Glow];
const CHOICES: [Key; 9] = [Key::Snow, Key::GlassStyle, Key::LaunchpadStyle, Key::Seasonal, Key::DockTint, Key::DockTintColor, Key::WindowPreview,Key::WinSpotlight,Key::DockPosition];
const TINT_NAMES: [&str; 5] = ["None", "Auto", "Dark", "Light", "Colour"];
const TINT_COLOR_NAMES: [&str; 6] = ["Blue", "Purple", "Pink", "Orange", "Green", "Custom…"];
/// Tint colour option that opens the Windows colour picker (any colour)
const TINT_CUSTOM: usize = 5;
/// A picked colour travels as a value: CUSTOM_RGB + 0xRRGGBB
const CUSTOM_RGB: f64 = 1000.0;

/// Write a change into a config. Returns false if nothing changed.
pub fn apply(c: &mut Config, k: Key, v: f64) -> bool {
    let on = v >= 0.5;
    let before = (c.icon_size, c.magnify, c.genie_ms, c.magnify_speed, c.hide_delay_ms, c.hide_speed, c.dock_gap);
    let flag = match k {
        Key::WindowsLogo=>Some(&mut c.windows_logo),
        Key::GlassStyle=>{
            let Some(&next)=MATERIALS.get(v as usize) else{return false};
            return std::mem::replace(&mut c.glass,next)!=next;
        }
        Key::Transmission|Key::Blur|Key::Refraction|Key::Highlight|Key::Glow=>{
            let n=v.round().clamp(0.,100.) as u8;
            return std::mem::replace(&mut c.glass[OPTICS.iter().position(|&x|x==k).unwrap()],n)!=n;
        }
        Key::IconSize => {
            c.icon_size = v.round().clamp(config::ICON_SIZE.0, config::ICON_SIZE.1);
            None
        }
        Key::Magnify => {
            c.magnify = ((v * 20.0).round() / 20.0).clamp(config::MAGNIFY.0, config::MAGNIFY.1);
            None
        }
        Key::GenieMs => {
            c.genie_ms = ((v / 10.0).round() * 10.0).clamp(config::GENIE_MS.0, config::GENIE_MS.1);
            None
        }
        Key::MagnifySpeed => {
            c.magnify_speed = ((v * 20.0).round() / 20.0).clamp(config::SPEED.0, config::SPEED.1);
            None
        }
        Key::HideDelay => {
            c.hide_delay_ms = ((v / 10.0).round() * 10.0).clamp(config::HIDE_DELAY_MS.0, config::HIDE_DELAY_MS.1);
            None
        }
        Key::HideSpeed => {
            c.hide_speed = ((v * 20.0).round() / 20.0).clamp(config::SPEED.0, config::SPEED.1);
            None
        }
        Key::InterfaceFont => {
            let fonts = crate::gfx::interface_fonts();
            let face = &fonts[(v.round() as usize).min(fonts.len() - 1)];
            let changed = &c.interface_font != face;
            c.interface_font.clone_from(face);
            return changed;
        }
        Key::Language => {
            let l = LANGUAGES[(v.round() as usize).min(LANGUAGES.len() - 1)].0;
            let changed = c.language != l;
            c.language = l.into();
            return changed;
        }
        Key::LaunchpadStyle => {
            let l = STYLES[(v.round() as usize).min(STYLES.len() - 1)];
            let changed = c.launchpad_style != l;
            c.launchpad_style = l.into();
            return changed;
        }
        Key::Seasonal => {
            let s = SEASONS[(v.round() as usize).min(SEASONS.len() - 1)];
            let changed = c.seasonal != s;
            c.seasonal = s.into();
            return changed;
        }
        Key::WindowPreview => {
            let p = PREVIEWS[(v.round() as usize).min(PREVIEWS.len() - 1)];
            let changed = c.window_preview != p;
            c.window_preview = p.into();
            return changed;
        }
        Key::DockPosition => {
            let p = config::POSITIONS[(v.round() as usize).min(config::POSITIONS.len() - 1)];
            let changed = c.dock_position != p;
            c.dock_position = p.into();
            return changed;
        }
        Key::DockHidden => Some(&mut c.dock_hidden),
        Key::WindowDots => Some(&mut c.window_dots),
        Key::ClickCycles => Some(&mut c.click_cycles),
        Key::MenuBarFullscreen => Some(&mut c.menu_bar_fullscreen),
        Key::DockTint => {
            let s = config::TINTS[(v.round() as usize).min(config::TINTS.len() - 1)];
            let changed = c.dock_tint != s;
            c.dock_tint = s.into();
            return changed;
        }
        Key::DockTintColor => {
            let s = if v >= CUSTOM_RGB {
                format!("#{:06X}", (v - CUSTOM_RGB).round() as u32 & 0xFF_FFFF)
            } else if (v.round() as usize) < config::TINT_COLORS.len() {
                config::TINT_COLORS[v.round() as usize].0.to_string()
            } else {
                return false; // "Custom…" itself: the picker sends the colour
            };
            let changed = c.dock_tint_color != s || c.dock_tint != "color";
            c.dock_tint_color = s;
            c.dock_tint = "color".into(); // picking a colour is asking for it
            return changed;
        }
        Key::DockGap => {
            c.dock_gap = v.round().clamp(config::DOCK_GAP.0, config::DOCK_GAP.1);
            None
        }
        Key::DockTintStrength => {
            let s = ((v * 20.0).round() / 20.0).clamp(0.0, 1.0);
            let changed = c.dock_tint_strength != s;
            c.dock_tint_strength = s;
            return changed;
        }
        Key::Snow => {
            let mode = EFFECTS[(v.round() as usize).min(3)];
            let changed = c.precipitation != mode;
            c.snow = mode != "off";
            c.precipitation = mode.into();
            return changed;
        }
        Key::StageSidebar => Some(&mut c.stage_sidebar),
        Key::StageIconsOnly => Some(&mut c.stage_icons_only),
        Key::Stage => Some(&mut c.stage_manager),
        Key::AutoHide => Some(&mut c.auto_hide),
        Key::HideMaximized => Some(&mut c.hide_maximized),
        Key::Recents => Some(&mut c.show_recents),
        Key::WindowFan => Some(&mut c.window_fan),
        Key::Downloads => Some(&mut c.downloads_stack),
        Key::Batteries => Some(&mut c.dock_batteries),
        Key::Tiles => Some(&mut c.icon_tiles),
        Key::Badges => Some(&mut c.badges),
        Key::HideTaskbar => Some(&mut c.hide_taskbar),
        Key::DockStatus=>Some(&mut c.dock_status),
        Key::MenuBar => Some(&mut c.menu_bar),
        Key::Widgets => Some(&mut c.desktop_widgets),
        Key::Switcher => Some(&mut c.app_switcher),
        Key::ThisScreen => Some(&mut c.switcher_this_screen),
        Key::PerWindow => Some(&mut c.switcher_per_window),
        Key::AltBacktick => Some(&mut c.alt_backtick),
        Key::UpdateCheck => Some(&mut c.update_check),
        Key::RightDesktop=>Some(&mut c.right_actions[0]),
        Key::RightOverview=>Some(&mut c.right_actions[1]),
        Key::RightSnip=>Some(&mut c.right_actions[2]),
        Key::RightLock=>Some(&mut c.right_actions[3]),
        Key::WinSpotlight => {
            let old=(c.win_launchpad,c.win_spotlight,c.win_fullscreen);
            (c.win_launchpad,c.win_spotlight,c.win_fullscreen)=(v==1.||v==3.,v==2.,v==3.);
            return old!=(c.win_launchpad,c.win_spotlight,c.win_fullscreen)
        }
        Key::SpotlightHotkey => Some(&mut c.spotlight_hotkey),
        Key::BatteryPct => Some(&mut c.battery_percent),
        Key::SecondaryDocks => Some(&mut c.secondary_docks),
        Key::AiUsage => Some(&mut c.ai_usage),
        Key::ClaudeOAuth => Some(&mut c.claude_usage_oauth),
        Key::TrayIcons => Some(&mut c.tray_icons),
        Key::MenuBarSolid => Some(&mut c.menu_bar_solid),
        Key::Genie => Some(&mut c.genie),
        Key::ReduceMotion => Some(&mut c.reduce_motion),
        Key::LiveGlass => Some(&mut c.live_glass),
        Key::LaunchBounce => Some(&mut c.launch_bounce),
        Key::BounceUntilOpened => Some(&mut c.attention_repeat),
    };
    match flag {
        Some(f) => {
            let changed = *f != on;
            *f = on;
            changed
        }
        None => before != (c.icon_size, c.magnify, c.genie_ms, c.magnify_speed, c.hide_delay_ms, c.hide_speed, c.dock_gap),
    }
}

#[test]
fn win_choice_roundtrip(){
    let mut c=Config::default();
    for i in [1.,2.,3.,0.]{assert!(apply(&mut c,Key::WinSpotlight,i));assert_eq!(value_of(&c,Key::WinSpotlight),i);}
}

pub fn reset_animations(c: &mut Config) {
    let d = Config::default();
    c.genie_ms = d.genie_ms;
    c.magnify_speed = d.magnify_speed;
    c.hide_delay_ms = d.hide_delay_ms;
    c.hide_speed = d.hide_speed;
    c.reduce_motion = d.reduce_motion;
    c.launch_bounce = d.launch_bounce;
    c.attention_repeat = d.attention_repeat;
}

/// The settings in this window whose value differs from the default, with the default value.
pub fn defaults_differing(c: &Config) -> Vec<(Key, f64)> {
    let d = Config::default();
    let mut all=d.clone();
    all.stage_manager=true;
    all.menu_bar=true;
    all.ai_usage=true;
    all.app_switcher=true;
    let mut keys=Vec::new();
    for pane in 0..PANES.len(){
        for (_,rows) in pane_groups(pane,&all){
            for row in rows{
                match row{
                    Row::Slider(k,..)|Row::Switch(k,_)|Row::Choice(k,..)|Row::Dropdown(k)=>keys.push(k),
                    _=>{}
                }
            }
        }
    }
    keys.into_iter().filter_map(|k| {
        let v = value_of(&d, k);
        (value_of(c, k) != v).then_some((k, v))
    }).collect()
}

/// Set up once at start: a change only takes effect after a restart.
fn needs_restart(k: Key) -> bool {
    matches!(k, Key::MenuBar | Key::Widgets | Key::Switcher | Key::ClaudeOAuth)
}

/// The restart-only settings, in the order `Settings::started` keeps them.
fn restart_state(c: &Config) -> [bool; 4] {
    [c.menu_bar, c.desktop_widgets, c.app_switcher, c.claude_usage_oauth]
}

enum Row {
    Quick(u32),
    Dropdown(Key),
    /// label on the left, a popup menu of these options on the right
    Menu(Key, &'static str, &'static [&'static str]),
    Switch(Key, &'static str),
    Slider(Key, &'static str, f64, f64),
    /// a segmented control: one of these options
    Choice(Key, &'static str, &'static [&'static str]),
    /// grey explanation under the rows above
    Note(&'static str),
    /// colour dots for a choice, the last one opening the colour picker
    Swatches(Key, &'static str),
}

const ID_CHECK: u32 = 116;
const ID_RESTART: u32 = 100;
const ID_RESET_ALL: u32 = 103;
const ID_OVERVIEW:u32=105;
const ID_NOTICES:u32=106;
const ID_WIDGETS: u32 = 104;
const ID_CLOSE: u32 = 110;
const ID_MIN: u32 = 111;
const ID_ZOOM: u32 = 112;
const ID_CHOICE: u32 = 200; // 200 + option index
const ID_LANGUAGE: u32 = 113;
const ID_FONT: u32 = 114;
const ID_DOCK_POS: u32 = 115;

const W: f32 = 768.0;
const COL_GAP: f32 = 30.0;
const SWITCH_H: f32 = 31.0;
const SLIDER_H: f32 = 56.0;
const CHOICE_H: f32 = 44.0;
const GROUP_R: f32 = 16.0;
const INSET: f32 = 16.0;
/// the title row, which drags the window
const TITLE_H: f32 = 22.0;

/// Navigation order and localized titles.
const PANES: [&str;6]=["Dock","Menu Bar","Desktop","General","Liquid Glass","Dock shortcuts"];
const ID_PANE: u32 = 120; // 120 + page
const SIDE_W: f32 = 170.0;
/// Reserve enough space for the Dock controls at the same window height.
const PANE_H: f32 = 606.0;

fn claude_login_present()->bool{
    std::env::var_os("USERPROFILE").is_some_and(|h|
        std::path::PathBuf::from(h).join(".claude").join(".credentials.json").is_file())
}

/// A page's groups: (title, rows); rows that do nothing in the current setup are left out.
fn pane_groups(p: usize, c: &Config) -> Vec<(&'static str, Vec<Row>)> {
    let mut v: Vec<(&'static str, Vec<Row>)> = Vec::new();
    use Key::*;
    use Row::Switch as S;
    match p {
        0 => {
            let mut behavior=vec![
                S(AutoHide,"Automatically hide the dock"),
                S(HideMaximized,"Hide Dock when a window is maximized"),
                S(DockHidden,"Completely hide Dock"),
                Row::Choice(DockPosition,"Screen position",&POS_NAMES),
                Row::Slider(IconSize,"Dock size",16.,128.),
                S(SecondaryDocks,"Bottom dock on every monitor"),
                S(WindowFan,"Preview windows on hover"),
                S(ClickCycles,"Click cycles through an app's windows"),
            ];
            if c.dock_position=="bottom" {
                let (lo,hi)=config::DOCK_GAP;
                behavior.insert(5,Row::Slider(DockGap,"Distance from bottom",lo,hi));
            }
            v.push(("Dock behavior",behavior));
            v.push(("Dock items",vec![
                S(Recents,"Show recent apps"), S(Downloads,"Show Downloads stack"),
                S(Batteries,"Show battery when a supported device connects"), S(Badges,"Notification badges"),
            ]));
            v.push(("Animation",vec![
                S(Genie,"Animate minimize and restore"),
                S(LaunchBounce,"Bounce icons while apps open"), S(ReduceMotion,"Reduce motion"),
            ]));
        }
        1 => {
            let mut bar=vec![S(MenuBar,"Menu bar")];
            if c.menu_bar {
                bar.push(S(WindowsLogo,"Use Windows logo instead of Apple"));
                bar.push(S(MenuBarFullscreen,"Keep menu bar over non-exclusive full screen"));
                bar.push(S(BatteryPct,"Battery percentage"));
                bar.push(S(TrayIcons,"Background apps button"));
            }
            bar.push(S(DockStatus,"Show Dock status when the menu bar is off"));
            if !c.menu_bar && c.dock_status {
                bar.push(Row::Note(if c.dock_hidden {"Run macdock.exe --settings to reopen settings."}
                    else {"If space is limited, right-click a Dock icon for the system menu."}));
            }
            v.push(("Status area",bar));
            if c.menu_bar {
                let mut ai=vec![S(AiUsage,"AI usage in the menu bar")];
                if c.ai_usage {
                    ai.push(S(ClaudeOAuth,"Read limits from Claude Code login"));
                }
                ai.push(Row::Note("Usage comes from local logs. Only Claude quota lookup sends a request to Anthropic."));
                v.push(("Usage tracking",ai));
            }
            v.push(("Windows taskbar",vec![S(HideTaskbar,"Hide the Windows taskbar")]));
        }
        2 => {
            let mut group=vec![S(Stage,"Stage Manager")];
            if c.stage_manager {
                group.push(S(StageSidebar,"Show recent apps on the left"));
                group.push(S(StageIconsOnly,"Use icons and titles instead of live previews"));
                group.push(Row::Note(if c.stage_sidebar{"The sidebar steps aside for overlapping windows. Scroll to browse groups."}else{"Move to the middle of the left edge to reveal window groups."}));
            }
            v.push(("Window groups",group));
            v.push(("Quick Switcher",vec![Row::Quick(0),Row::Quick(1),Row::Note("Hold, point and release. Esc cancels. Cannot be used with Stage Manager.")]));
            v.push(("Widgets",vec![S(Widgets,"Desktop widgets")]));
            v.push(("Weather effects",vec![Row::Choice(Snow,"Mode",&EFFECT_NAMES)]));
        }
        5=>v.push(("Quick actions",vec![
            S(RightDesktop,"Show desktop"),S(RightOverview,"Mission Control"),
            S(RightSnip,"Take screenshot"),S(RightLock,"Lock computer"),
        ])),
        4=>{
            v.push(("Appearance",vec![Row::Choice(GlassStyle,"Style",&["Native","Clarity","Frosted","Crystal","Minimal"])]));
            v.push(("",OPTICS.into_iter().zip(["Transparency","Background blur","Refraction","Edge highlights","Pointer light"]).map(|(k,label)|Row::Slider(k,label,0.,100.)).collect()));
        }
        _ => {
            v.push(("",vec![Row::Dropdown(Language), S(UpdateCheck,"Automatically check GitHub for updates")]));
            v.push(("Search",vec![Row::Choice(WinSpotlight,"Windows key",&["Start menu","Apps window","Spotlight","Full-screen Launchpad"]),S(SpotlightHotkey,"Alt+Space opens Spotlight")]));
            let mut tab=vec![S(Switcher,"Mac-style Alt+Tab")];
            if c.app_switcher {
                tab.push(S(ThisScreen,"Alt+Tab: windows on this screen only"));
                tab.push(S(PerWindow,"Alt+Tab: one entry per window"));
                tab.push(S(AltBacktick,"Alt+` switches between an app's windows"));
            }
            v.push(("Window switching",tab));
        }
    }
    v
}

// Dimensions and coordinates are in screen pixels, including on monitors above the primary.
fn font_menu_layout(anchor_y: i32, top: i32, bottom: i32, dpi: u32) -> (i32, u32, bool) {
    let px = |dip: i32| (dip * dpi as i32 + 48) / 96;
    let field_top = anchor_y - px(26);
    let above = (field_top - top - px(8)).max(0);
    let below = (bottom - anchor_y - px(8)).max(0);
    let limit = px(280);
    if below < limit && above > below {
        (field_top, above.min(limit).max(1) as u32, true)
    } else {
        (anchor_y, below.min(limit).max(1) as u32, false)
    }
}

fn font_name(index: usize) -> &'static str {
    if index == 0 { t("Auto") } else { &crate::gfx::interface_fonts()[index] }
}

pub struct Settings {
    editor: Option<Box<Editor>>,
    advanced:bool,
    claude_login:bool,
    cfg: Config,
    /// the restart-only settings as this process started with them
    started: [bool; 4],
    /// "Reset to Defaults" was clicked once: the next click on it resets
    confirm_reset: bool,
    /// the sidebar page shown
    pane: usize,
}

impl Settings {
    pub fn new(cfg: &Config) -> Settings {
        Settings { editor:None,advanced:false,claude_login:claude_login_present(), cfg: cfg.clone(), started: restart_state(cfg), confirm_reset: false, pane: 0 }
    }

    /// The restart-only settings this process is actually running with.
    pub fn set_started(&mut self, started: [bool; 4]) {
        self.started = started;
    }

    fn restart_due(&self) -> bool {
        restart_state(&self.cfg) != self.started
    }

    fn value(&self, k: Key) -> f64 {
        value_of(&self.cfg, k)
    }

    fn label(&self, k: Key) -> String {
        let v = self.value(k);
        match k {
            Key::IconSize | Key::DockGap => crate::i18n::fmt!("{v:.0} px", "{v:.0} 像素"),
            Key::Magnify => {
                if v <= 1.001 {
                    t("Off").into()
                } else {
                    format!("{v:.2}×")
                }
            }
            Key::GenieMs | Key::HideDelay => crate::i18n::fmt!("{:.2} s", "{:.2} 秒", v / 1000.0),
            Key::MagnifySpeed | Key::HideSpeed => format!("{v:.2}×"),
            k if OPTICS.contains(&k)=>format!("{v:.0}%"),
            Key::DockTintStrength => format!("{:.0}%", v * 100.0),
            _ => String::new(),
        }
    }

    /// A slider's min and max as drawn; None for switches and choices.
    fn range(k: Key) -> Option<(f64, f64)> {
        if k==Key::IconSize{return Some(config::ICON_SIZE);}
        if k==Key::DockGap{return Some(config::DOCK_GAP);}
        if OPTICS.contains(&k){return Some((0.,100.));}
        let mut every = Config::default();
        (every.dock_tint, every.seasonal) = ("color".into(), "on".into());
        (every.menu_bar, every.ai_usage, every.app_switcher, every.genie) = (true, true, true, true);
        (0..PANES.len()).flat_map(|p| pane_groups(p, &every)).flat_map(|(_, rows)| rows).find_map(|r| match r {
            Row::Slider(key, _, lo, hi) if key == k => Some((lo, hi)),
            _ => None,
        })
    }

    fn key_of(id: u32) -> Option<Key> {
        ALL.get(id.checked_sub(1)? as usize).copied()
    }

    fn slider_of(id: u32) -> Option<(Key, f64, f64)> {
        let k = Self::key_of(id)?;
        Self::range(k).map(|(lo, hi)| (k, lo, hi))
    }

    fn set(&mut self, k: Key, v: f64, done: bool) {
        if apply(&mut self.cfg, k, v) || done {
            if k == Key::Language {
                crate::i18n::set(&self.cfg.language); // this window redraws before the app sees the change
            }
            if k == Key::InterfaceFont { crate::gfx::set_interface_font(&self.cfg.interface_font); }
            push(Ev::Settings(Change::Set(k, v, done)));
        }
    }

    fn slide(&mut self, id: u32, fx: f32, done: bool) {
        let Some((k, lo, hi)) = Self::slider_of(id) else { return };
        self.set(k, lo + (hi - lo) * fx.clamp(0.0, 1.0) as f64, done);
    }

    fn group(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32, title: &str, rows: &[Row]) -> f32 {
        let top = if title.is_empty() { y } else {
            ui.text(x + 6.0, y, t(title), 12.5, 600, (207,220,242,211), w-12.);
            y + 22.0
        };
        let switch_h=if self.pane==0 {28.}else{SWITCH_H};
        let slider_h=if self.pane==0 {32.}else{SLIDER_H};
        let h: f32 = rows
            .iter()
            .map(|r| match r {
                Row::Quick(_) | Row::Switch(..) => switch_h,
                Row::Slider(..) => slider_h,
                Row::Dropdown(_) | Row::Menu(..) | Row::Choice(..) | Row::Swatches(..) => CHOICE_H,
                Row::Note(s) => note_h(ui, t(s), w),
            })
            .sum();
        if let Some(path)=crate::gfx::rrect(x,top,w,h,GROUP_R) {
            ui.gradient(&path,(x,top),(x+w*0.08,top+h),&[(0.,(210,222,255,25)),(1.,(192,207,238,15))]);
        }
        ui.outline(x,top,w,h,GROUP_R,0.8,white(23));
        let mut ry = top;
        let n = rows.len();
        for (i, r) in rows.iter().enumerate() {
            match *r {
                Row::Quick(row) => {
                    let cy=ry+switch_h/2.;
                    if ui.hit(9100+row,x+3.,ry,w-6.,switch_h) {ui.fill(x+4.,ry+2.,w-8.,switch_h-4.,12.,white(15));}
                    let (title,value)=if row==0 {("Trigger",crate::dock::quick::label(self.cfg.quick.trigger))} else {("Eight directions","Arrange apps…")};
                    ui.text_mid(x+INSET,cy,t(title),13.5,400,white(240),w*0.42);
                    let tw=ui.smooth_label_width(t(value),12.5).min(w*0.50-INSET);
                    ui.smooth_label_mid(x+w-INSET-tw-18.,cy,t(value),12.5,white(215),Some(tw+1.));
                    ui.glyph(x+w-INSET-5.,cy,'\u{E76C}',10.,white(173));
                    ry+=switch_h;
                }
                Row::Switch(k, label) => {
                    let on=self.value(k)>=0.5;
                    let id=id_of(k);
                    let cy=ry+switch_h/2.;
                    let needs_bottom=matches!(k,Key::DockStatus|Key::RightDesktop|Key::RightOverview|Key::RightSnip|Key::RightLock);
                    let disabled=matches!(k,Key::AutoHide|Key::HideMaximized) && self.cfg.dock_hidden ||
                        needs_bottom && (self.cfg.dock_hidden || self.cfg.dock_position!="bottom");
                    let hover=!disabled && ui.hit(id,x+3.,ry,w-6.,switch_h);
                    if hover {ui.fill(x+4.,ry+2.,w-8.,switch_h-4.,12.,white(if ui.pressed==Some(id){26}else{13}));}
                    let label=t(label);
                    let note=t(if disabled && needs_bottom {
                        if self.cfg.dock_hidden {"Dock hidden"} else {"Bottom only"}
                    } else {"restart"});
                    let nw=if needs_restart(k) || disabled && needs_bottom{ui.text_w(note,10.5,500)+14.}else{0.};
                    let right=x+w-INSET-34.;
                    ui.text_mid(x+INSET,cy,label,13.5,400,white(if disabled{95}else{242}),right-x-INSET-20.-nw);
                    if nw>0. {
                        let nx=right-nw-12.;
                        ui.fill(nx,cy-8.,nw,16.,8.,white(16));
                        ui.text_mid(nx+7.,cy,note,10.5,500,(203,215,236,205),nw-10.);
                    }
                    ui.fill(right,cy-10.,34.,20.,10.,if disabled{white(22)}else if on{(32,136,255,255)}else{white(59)});
                    ui.outline(right,cy-10.,34.,20.,10.,0.7,white(39));
                    let cx=right+if on{24.}else{10.};
                    ui.circle(cx,cy+0.7,8.6,(0,0,0,48));
                    ui.circle(cx,cy,if ui.pressed==Some(id){7.}else{8.},white(if disabled{95}else{255}));
                    ry += switch_h;
                }
                Row::Slider(k,label,lo,hi) if self.pane==0 => {
                    let cy=ry+slider_h/2.;
                    ui.text_mid(x+INSET,cy,t(label),13.,400,white(235),172.);
                    let val=self.label(k);
                    let vw=ui.text_w(&val,12.,400);
                    ui.text_mid(x+w-INSET-vw,cy,&val,12.,400,white(190),0.);
                    let f=((self.value(k)-lo)/(hi-lo)).clamp(0.,1.) as f32;
                    slider(ui,id_of(k),x+INSET+182.,cy-KNOB,w-2.*INSET-256.,f);
                    ry+=slider_h;
                }
                Row::Slider(k, label, lo, hi) => {
                    ui.text_mid(x + INSET, ry + 17.0, t(label), 13.0, 400, white(0xEB), w - 110.0);
                    let val = self.label(k);
                    let vw = ui.text_w(&val, 12.0, 400);
                    ui.text_mid(x + w - INSET - vw, ry + 17.0, &val, 12.0, 400, white(0x8C), 0.0);
                    let f = ((self.value(k) - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
                    slider(ui, id_of(k), x + INSET, ry + 30.0, w - 2.0 * INSET, f);
                    ry += SLIDER_H;
                }
                Row::Menu(key, caption, opts) => {
                    let selected = (self.value(key) as usize).min(opts.len() - 1);
                    let cy = ry + CHOICE_H / 2.0;
                    ui.text_mid(x + INSET, cy, t(caption), 13.0, 400, white(0xEB), 0.0);
                    let name = t(opts[selected]);
                    let width = 132.0;
                    let left = x + w - INSET - width;
                    let hover = ui.hit(ID_DOCK_POS, left, cy - 13.0, width, 26.0);
                    ui.fill(left, cy - 13.0, width, 26.0, 7.0, white(if hover { 0x42 } else { 0x28 }));
                    ui.text_mid(left + 10.0, cy, name, 12.0, 500, white(0xEB), width - 36.0);
                    ui.glyph(left + width - 14.0, cy, '\u{E70D}', 10.0, white(0xC0));
                    ry += CHOICE_H;
                }
                Row::Dropdown(key) => {
                    let selected = self.value(key) as usize;
                    let (id, caption, name) = if key == Key::InterfaceFont {
                        (ID_FONT, "Interface font", font_name(selected))
                    } else {
                        (ID_LANGUAGE, "Language", t(LANGUAGES[selected].1))
                    };
                    let cy = ry + CHOICE_H / 2.0;
                    ui.text_mid(x + INSET, cy, t(caption), 13.0, 400, white(0xEB), 0.0);
                    let width = if key == Key::InterfaceFont {
                        w - 2.0 * INSET - ui.text_w(t(caption), 13.0, 400) - 12.0
                    } else { 132.0 };
                    let left = x + w - INSET - width;
                    let hover = ui.hit(id, left, cy - 13.0, width, 26.0);
                    ui.fill(left, cy - 13.0, width, 26.0, 7.0, white(if hover { 0x42 } else { 0x28 }));
                    ui.text_mid(left + 10.0, cy, name, 12.0, 500, white(0xEB), width - 36.0);
                    ui.glyph(left + width - 14.0, cy, '\u{E70D}', 10.0, white(0xC0));
                    ry += CHOICE_H;
                }
                Row::Choice(k, label, opts) => {
                    ui.text_mid(x + INSET, ry + CHOICE_H / 2.0, t(label), 13.0, 400, white(0xEB), 0.0);
                    let cur = self.value(k).round() as usize;
                    // segments shrink their padding to leave room for the label (five options: Glass tint)
                    let text_w: Vec<f32> = opts.iter().map(|o| ui.text_w(t(o), 12.0, 500)).collect();
                    let room = w - 2.0 * INSET - ui.text_w(t(label), 13.0, 400) - 16.0;
                    let pad = ((room - text_w.iter().sum::<f32>()) / opts.len() as f32).clamp(10.0, 22.0);
                    let seg_w: Vec<f32> = text_w.iter().map(|tw| tw + pad).collect();
                    let total: f32 = seg_w.iter().sum();
                    let (sx, sy, sh) = (x + w - INSET - total, ry + (CHOICE_H - 26.0) / 2.0, 26.0);
                    ui.fill(sx, sy, total, sh, 13.0, (8,14,29,110));
                    let mut cx = sx;
                    for (j, o) in opts.iter().enumerate() {
                        let sw = seg_w[j];
                        let row = CHOICES.iter().position(|&key| key == k).unwrap() as u32;
                        let hov = ui.hit(ID_CHOICE + 10 * row + j as u32, cx, sy, sw, sh);
                        if j == cur {
                            ui.fill(cx + 2.0, sy + 2.0, sw - 4.0, sh - 4.0, 11., (40,133,245,245));
                        } else if hov {
                            ui.fill(cx + 2.0, sy + 2.0, sw - 4.0, sh - 4.0, 11., white(0x24));
                        }
                        ui.text_mid(cx + pad / 2.0, sy + sh / 2.0, t(o), 12.0, 500, white(if j == cur { 0xFF } else { 0xB3 }), 0.0);
                        cx += sw;
                    }
                    ry += CHOICE_H;
                }
                Row::Swatches(k, label) => {
                    let cy = ry + CHOICE_H / 2.0;
                    ui.text_mid(x + INSET, cy, t(label), 13.0, 400, white(0xEB), 0.0);
                    let row = CHOICES.iter().position(|&key| key == k).unwrap() as u32;
                    let cur = self.value(k).round() as usize;
                    let custom = config::tint_rgb(&self.cfg.dock_tint_color).filter(|_| cur == TINT_CUSTOM);
                    const R: f32 = 9.0;
                    const STEP: f32 = 28.0;
                    let n = TINT_COLOR_NAMES.len();
                    let x0 = x + w - INSET - R - (n - 1) as f32 * STEP;
                    for j in 0..n {
                        let cx = x0 + j as f32 * STEP;
                        let hov = ui.hit(ID_CHOICE + 10 * row + j as u32, cx - R - 3.0, cy - R - 3.0, 2.0 * R + 6.0, 2.0 * R + 6.0);
                        if hov || j == cur { ui.circle(cx, cy, R + 3.0, white(if j == cur { 0xD0 } else { 0x40 })); }
                        if j < config::TINT_COLORS.len() {
                            let (r, g, b) = config::TINT_COLORS[j].1;
                            ui.circle(cx, cy, R, (r, g, b, 255));
                        } else if let Some((r, g, b)) = custom {
                            ui.circle(cx, cy, R, (r, g, b, 255));
                        } else {
                            // the picker: a ring of the named colours around a plus
                            for (q, (_, (r, g, b))) in config::TINT_COLORS.iter().enumerate() {
                                let a = q as f32 / config::TINT_COLORS.len() as f32 * std::f32::consts::TAU;
                                ui.circle(cx + 4.5 * a.cos(), cy + 4.5 * a.sin(), 4.6, (*r, *g, *b, 255));
                            }
                            ui.glyph(cx, cy, '\u{E710}', 8.0, white(0xFF));
                        }
                        if j == cur { ui.circle(cx, cy, 3.0, white(0xFF)); }
                    }
                    ry += CHOICE_H;
                }
                Row::Note(s) => {
                    let s = t(s);
                    let nh = note_h(ui, s, w);
                    ui.text_wrap(x + INSET, ry + 8.0, s, 11.5, 400, (203,215,237,190), w - 2.0 * INSET);
                    ry += nh;
                }
            }
            if i + 1 < n && !matches!(rows[i + 1], Row::Note(_)) {
                ui.fill(x + INSET, ry - 0.35, w - 2.0 * INSET, 0.7, 0.0, white(22));
            }
        }
        ry
    }
}

/// A setting's value as the window shows it: a switch as 0/1, a choice as its index.
fn value_of(c: &Config, k: Key) -> f64 {
    let b = |x: bool| if x { 1.0 } else { 0.0 };
    match k {
        Key::WindowsLogo=>b(c.windows_logo),
        Key::GlassStyle=>MATERIALS.iter().position(|x|*x==c.glass).unwrap_or(5) as f64,
        Key::Transmission|Key::Blur|Key::Refraction|Key::Highlight|Key::Glow=>c.glass[OPTICS.iter().position(|&x|x==k).unwrap()] as f64,
        Key::IconSize => c.icon_size,
        Key::Magnify => c.magnify,
        Key::GenieMs => c.genie_ms,
        Key::MagnifySpeed => c.magnify_speed,
        Key::HideDelay => c.hide_delay_ms,
        Key::HideSpeed => c.hide_speed,
        Key::InterfaceFont => crate::gfx::interface_font_index(&c.interface_font) as f64,
        Key::Language => LANGUAGES.iter().position(|&(code, _)| code == c.language).unwrap_or(0) as f64,
        Key::LaunchpadStyle => STYLES.iter().position(|l| *l == c.launchpad_style).unwrap_or(0) as f64,
        Key::Seasonal => SEASONS.iter().position(|l| *l == c.seasonal).unwrap_or(0) as f64,
        Key::WindowPreview => PREVIEWS.iter().position(|l| *l == c.window_preview).unwrap_or(0) as f64,
        Key::DockPosition => config::POSITIONS.iter().position(|l| *l == c.dock_position).unwrap_or(1) as f64,
        Key::DockHidden => b(c.dock_hidden),
        Key::WindowDots => b(c.window_dots),
        Key::ClickCycles => b(c.click_cycles),
        Key::MenuBarFullscreen => b(c.menu_bar_fullscreen),
        Key::DockTint => config::TINTS.iter().position(|l| *l == c.dock_tint).unwrap_or(0) as f64,
        // a #RRGGBB from config.json highlights none of the named ones
        Key::DockTintColor => config::TINT_COLORS.iter().position(|(n, _)| n.eq_ignore_ascii_case(&c.dock_tint_color)).map_or(TINT_CUSTOM as f64, |i| i as f64),
        Key::DockTintStrength => c.dock_tint_strength,
        Key::DockGap => c.dock_gap,
        Key::Snow => EFFECTS.iter().position(|x| *x == c.precipitation).unwrap_or(0) as f64,
        Key::StageSidebar => b(c.stage_sidebar),
        Key::StageIconsOnly => b(c.stage_icons_only),
        Key::Stage => b(c.stage_manager),
        Key::AutoHide => b(c.auto_hide),
        Key::HideMaximized => b(c.hide_maximized),
        Key::Recents => b(c.show_recents),
        Key::WindowFan => b(c.window_fan),
        Key::Downloads => b(c.downloads_stack),
        Key::Batteries => b(c.dock_batteries),
        Key::Tiles => b(c.icon_tiles),
        Key::Badges => b(c.badges),
        Key::HideTaskbar => b(c.hide_taskbar),
        Key::DockStatus=>b(c.dock_status),
        Key::MenuBar => b(c.menu_bar),
        Key::Widgets => b(c.desktop_widgets),
        Key::Switcher => b(c.app_switcher),
        Key::ThisScreen => b(c.switcher_this_screen),
        Key::PerWindow => b(c.switcher_per_window),
        Key::AltBacktick => b(c.alt_backtick),
        Key::UpdateCheck => b(c.update_check),
        Key::RightDesktop=>b(c.right_actions[0]),
        Key::RightOverview=>b(c.right_actions[1]),
        Key::RightSnip=>b(c.right_actions[2]),
        Key::RightLock=>b(c.right_actions[3]),
        Key::WinSpotlight => if c.win_spotlight {2.}else if c.win_launchpad&&c.win_fullscreen{3.}else{b(c.win_launchpad)},
        Key::SpotlightHotkey => b(c.spotlight_hotkey),
        Key::BatteryPct => b(c.battery_percent),
        Key::SecondaryDocks => b(c.secondary_docks),
        Key::AiUsage => b(c.ai_usage),
        Key::ClaudeOAuth => b(c.claude_usage_oauth),
        Key::TrayIcons => b(c.tray_icons),
        Key::MenuBarSolid => b(c.menu_bar_solid),
        Key::Genie => b(c.genie),
        Key::ReduceMotion => b(c.reduce_motion),
        Key::LiveGlass => b(c.live_glass),
        Key::LaunchBounce => b(c.launch_bounce),
        Key::BounceUntilOpened => b(c.attention_repeat),
    }
}

fn note_h(ui: &Ui, s: &str, w: f32) -> f32 {
    let lines = ui.wrapped_lines(s, 11.5, 400, w - 2.0 * INSET);
    lines.len() as f32 * ui.line_h(11.5, 400) + 16.0
}

const ALL: [Key; 65] = [Key::DockStatus,
    Key::RightDesktop,Key::RightOverview,Key::RightSnip,Key::RightLock,
    Key::WindowsLogo,Key::GlassStyle,Key::Transmission,Key::Blur,Key::Refraction,Key::Highlight,Key::Glow,
    Key::StageSidebar,
    Key::StageIconsOnly,
    Key::Stage,
    Key::IconSize, Key::Magnify, Key::AutoHide, Key::Recents, Key::WindowFan, Key::Downloads, Key::Batteries, Key::Tiles, Key::Badges,
    Key::HideTaskbar, Key::MenuBar, Key::Widgets, Key::Switcher, Key::ThisScreen, Key::PerWindow, Key::AltBacktick, Key::WinSpotlight, Key::SpotlightHotkey, Key::BatteryPct, Key::AiUsage, Key::ClaudeOAuth,
    Key::TrayIcons, Key::SecondaryDocks, Key::Genie, Key::GenieMs, Key::MagnifySpeed, Key::HideDelay, Key::HideSpeed, Key::ReduceMotion,
    Key::Language, Key::InterfaceFont, Key::LaunchpadStyle, Key::Seasonal, Key::Snow, Key::LiveGlass, Key::LaunchBounce, Key::BounceUntilOpened,
    Key::DockTint, Key::DockTintColor, Key::DockTintStrength, Key::DockGap, Key::DockPosition, Key::MenuBarSolid,
    Key::DockHidden, Key::WindowPreview, Key::WindowDots, Key::ClickCycles, Key::MenuBarFullscreen, Key::UpdateCheck, Key::HideMaximized,
];

fn id_of(k: Key) -> u32 {
    ALL.iter().position(|&x| x == k).unwrap_or(0) as u32 + 1
}

const KNOB: f32 = 9.0;

/// macOS settings slider: thin track, accent fill up to a white knob.
pub(crate) fn slider(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, f: f32) {
    // the spot spans the track exactly, so the press fraction is the value
    ui.hit(id, x, y - 6.0, w, 2.0 * KNOB + 12.0);
    let cy = y + KNOB;
    ui.fill(x, cy - 2.0, w, 4.0, 2.0, white(0x33));
    let kx = x + w * f;
    ui.fill(x, cy - 2.0, (kx - x).max(4.0), 4.0, 2.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
    let kx = kx.clamp(x + KNOB, x + w - KNOB);
    ui.circle(kx, cy + 1.0, KNOB, (0, 0, 0, 0x40));
    ui.circle(kx, cy, KNOB, white(255));
}

pub(crate) fn button(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, text: &str, primary: bool) {
    let hov = ui.hit(id, x, y, w, 30.0);
    let fill = match (primary, hov) {
        (true, false) => (ACCENT.0, ACCENT.1, ACCENT.2, 255),
        (true, true) => (0x30, 0x98, 0xFF, 255),
        (false, false) => white(0x1C),
        (false, true) => white(0x2A),
    };
    ui.fill(x, y, w, 30.0, 8.0, fill);
    let tw = ui.text_w(text, 13.0, 500);
    ui.text_mid(x + (w - tw) / 2.0, y + 15.0, text, 13.0, 500, white(0xF2), 0.0);
}

/// A button for a step that cannot be undone, asking to be clicked again.
pub(crate) fn button_red(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, text: &str) {
    let hov = ui.hit(id, x, y, w, 30.0);
    ui.fill(x, y, w, 30.0, 8.0, if hov { (0xFF, 0x4D, 0x45, 255) } else { (0xE5, 0x3E, 0x36, 255) });
    let tw = ui.text_w(text, 13.0, 500);
    ui.text_mid(x + (w - tw) / 2.0, y + 15.0, text, 13.0, 500, white(0xFF), 0.0);
}

/// Close, minimize, zoom: macOS window buttons at the left of the title row, their marks shown on hover.
pub(crate) fn traffic_lights(ui: &mut Ui, cy: f32) {
    const R: f32 = 6.0;
    const STEP: f32 = 20.0;
    let x0 = 2.0 + R;
    // one hover for the group, like macOS: all three marks show together
    let over: Vec<bool> = (0..3).map(|i| ui.hit(ID_CLOSE + i, x0 + i as f32 * STEP - R - 2.0, cy - R - 3.0, 2.0 * R + 4.0, 2.0 * R + 6.0)).collect();
    let hov = over.iter().any(|&h| h);
    let colors = [(0xFF, 0x5F, 0x57, 255), (0xFE, 0xBC, 0x2E, 255), (0x28, 0xC8, 0x40, 255)];
    let mark = (0x4D, 0x00, 0x00, 0xCC);
    for (i, c) in colors.iter().enumerate() {
        let cx = x0 + i as f32 * STEP;
        ui.circle(cx, cy, R, *c);
        if !hov {
            continue;
        }
        let d = 2.6;
        match i {
            0 => {
                ui.line(cx - d, cy - d, cx + d, cy + d, 1.2, mark);
                ui.line(cx - d, cy + d, cx + d, cy - d, 1.2, mark);
            }
            1 => ui.line(cx - 3.2, cy, cx + 3.2, cy, 1.2, mark),
            _ => {
                ui.line(cx - 3.2, cy, cx + 3.2, cy, 1.2, mark);
                ui.line(cx, cy - 3.2, cx, cy + 3.2, 1.2, mark);
            }
        }
    }
}

// A small vector desktop, rendered only when the settings window redraws.
// The elements follow the current configuration without a screenshot cache.
fn miniature(ui:&mut Ui,x:f32,y:f32,c:&Config,pane:usize){
    let (w,h)=(139.,78.);
    ui.fill(x-4.,y-2.,w+8.,h+8.,13.,(4,8,22,85));
    ui.fill(x-3.,y-3.,w+6.,h+6.,12.,white(62));
    if let Some(path)=crate::gfx::rrect(x,y,w,h,10.){
        ui.gradient(&path,(x,y),(x+w,y+h),&[(0.,(41,77,172,255)),(0.48,(110,203,255,255)),(1.,(243,179,229,255))]);
    }
    for (i,colors) in [
        [(0.,(62,136,249,255)),(0.62,(74,82,219,255)),(1.,(157,101,250,255))],
        [(0.,(22,52,137,255)),(0.6,(65,103,232,255)),(1.,(212,123,219,255))],
        [(0.,(15,31,99,255)),(0.65,(29,70,171,255)),(1.,(129,72,192,255))],
    ].iter().enumerate(){
        let d=i as f32;
        let mut b=tiny_skia::PathBuilder::new();
        b.move_to(x,y+21.+d*15.);
        b.cubic_to(x+43.,y+64.+d*4.,x+74.,y+8.+d*32.,x+w,y+18.+d*17.);
        b.line_to(x+w,y+h-10.);
        b.quad_to(x+w,y+h,x+w-10.,y+h);
        b.line_to(x+10.,y+h);
        b.quad_to(x,y+h,x,y+h-10.);
        b.close();
        if let Some(path)=b.finish(){ui.gradient(&path,(x,y),(x+w,y+h),colors);}
    }
    if c.menu_bar{
        ui.fill(x+4.,y+4.,131.,8.,4.,white(if pane==1{215}else{118}));
        for (dx,len) in [(8.,4.),(16.,16.),(36.,9.),(49.,10.),(115.,3.),(121.,9.)]{
            ui.fill(x+dx,y+7.,len,2.,1.,(16,35,83,175));
        }
        if c.tray_icons{ui.circle(x+104.,y+8.,1.4,(24,45,95,205));}
        if c.ai_usage{ui.circle(x+110.,y+8.,1.4,(37,74,198,220));}
    }
    if c.desktop_widgets{
        for i in 0..2{
            let dx=x+94.+i as f32*20.;
            ui.fill(dx,y+17.,18.,18.,5.,(26,38,99,117));
            ui.outline(dx,y+17.,18.,18.,5.,0.65,white(112));
            if i==0{
                ui.circle(dx+9.,y+26.,6.,white(230));
                ui.line(dx+9.,y+22.,dx+9.,y+26.,1.,(24,38,70,240));
                ui.line(dx+9.,y+26.,dx+12.,y+28.,1.,(24,38,70,240));
            }else{
                ui.circle(dx+9.,y+26.,4.,(255,210,91,255));
                ui.fill(dx+3.,y+26.,10.,4.,2.,white(224));
            }
        }
    }
    if c.stage_manager && c.stage_sidebar{
        for i in 0..2{
            ui.fill(x+5.,y+23.+i as f32*15.,17.,12.,2.5,(14,26,58,201));
            ui.outline(x+5.,y+23.+i as f32*15.,17.,12.,2.5,0.5,white(154));
        }
    }
    if c.dock_hidden {} else if c.auto_hide {ui.fill(x+53.,y+73.,33.,2.,1.,white(182));}
    else{
        ui.fill(x+23.,y+58.,93.,16.,7.,white(103));
        ui.outline(x+23.,y+58.,93.,16.,7.,0.8,white(162));
        for (i,(r,g,b)) in [(38,150,255),(255,252,250),(102,87,229),(255,114,104),(76,209,136),(254,182,63),(73,124,240)].into_iter().enumerate(){
            let a=x+28.+12.2*i as f32;
            ui.fill(a,y+61.,10.,10.,3.,(r,g,b,255));
            ui.outline(a,y+61.,10.,10.,3.,0.6,white(125));
            if i%2==0 {ui.circle(a+5.,y+66.,2.3,white(220));}
            else{ui.fill(a+2.,y+64.,6.,2.,1.,(23,50,126,154));}
        }
    }
    ui.outline(x,y,w,h,10.,0.8,white(88));
}

fn action(ui:&mut Ui,id:u32,x:f32,y:f32,w:f32,icon:char,title:&str,danger:bool){
    let hot=ui.hit(id,x,y,w,40.);
    ui.fill(x,y,w,40.,14.,white(if hot{36}else{19}));
    ui.outline(x,y,w,40.,14.,0.8,white(25));
    let tint=if danger{(255,146,139,255)}else{(146,197,255,255)};
    ui.glyph(x+21.,y+20.,icon,15.,tint);
    ui.text_mid(x+39.,y+20.,t(title),13.,500,if danger{tint}else{white(241)},w-65.);
    ui.glyph(x+w-17.,y+20.,'\u{E76C}',10.,white(137));
}

impl Content for Settings {
    fn fixed_height(&self)->Option<f32>{Some(TITLE_H+14.+PANE_H)}
    // This window has no backdrop blur. Keep desktop text out of the reading surface.
    fn panel_fill(&self)->(u8,u8,u8,u8){(26,28,34,255)}
    fn editing_apps(&self)->bool {self.editor.is_some()}
    fn quick_editor(&mut self,editor:Editor){self.pane=2;self.editor=Some(Box::new(editor));}
    fn escape(&mut self)->Cmd{
        if self.editor.take().is_some(){Cmd::None}else{Cmd::Close}
    }
    fn right_click(&mut self,id:u32)->Cmd{
        if let Some(ed)=&self.editor { ed.remove(id); }
        Cmd::None
    }
    fn drop_on(&mut self,a:u32,b:u32){
        if let Some(ed)=&self.editor {ed.move_to(a,b);}
    }
    fn app_drop(&mut self,id:u32,path:String){
        if let Some(ed)=&mut self.editor { ed.file(id,path); }
    }
    fn sync_settings(&mut self,c:&Config){
        self.cfg=c.clone();
    }
    fn width(&self) -> f32 {
        W
    }

    fn padding(&self) -> (f32, f32) {
        (20.0, 14.0)
    }

    fn drag_area(&self, _x: f32, y: f32) -> bool {
        y < TITLE_H + 11.0
    }

    fn redraw_on_move(&self) -> bool {
        false // rows light up per spot; a slider being dragged redraws through the press
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let cw = ui.w;
        let top=TITLE_H+14.;
        let bottom=top+PANE_H;
        let due=self.restart_due();
        // A single tinted material for the navigation column.
        if let Some(path)=crate::gfx::rrect(-11.,-5.,SIDE_W+22.,bottom+10.,17.){
            ui.gradient(&path,(-11.,0.),(SIDE_W,bottom),&[
                (0.,(66,97,153,124)),(0.47,(74,86,127,89)),(1.,(74,63,111,62))]);
        }
        ui.outline(-11.,-5.,SIDE_W+22.,bottom+10.,17.,0.85,white(26));
        traffic_lights(ui,TITLE_H/2.+4.);
        miniature(ui,(SIDE_W-139.)/2.,53.,&self.cfg,self.pane);
        let brand="MacDock";
        ui.text_mid((SIDE_W-ui.text_w(brand,18.,650))*0.5,160.,brand,18.,650,white(252),SIDE_W);
        let mut sy=193.;
        for (i,&name) in PANES.iter().enumerate(){
            let current=i==self.pane;
            let hot=ui.hit(ID_PANE+i as u32,0.,sy,SIDE_W,38.);
            if current{
                if let Some(path)=crate::gfx::rrect(0.,sy,SIDE_W,38.,12.){
                    ui.gradient(&path,(0.,sy),(SIDE_W,sy+38.),&[(0.,(36,142,255,244)),(1.,(40,103,234,240))]);
                }
                ui.outline(0.,sy,SIDE_W,38.,12.,0.8,white(59));
            }else if hot{ui.fill(0.,sy,SIDE_W,38.,12.,white(22));}
            let col=if current{white(255)}else{(185,206,244,255)};
            let cy=sy+19.;
            match i{
                0=>{
                    ui.outline(11.,cy-6.,20.,12.,4.,1.4,col);
                    for j in 0..3{ui.fill(14.+j as f32*5.2,cy-2.,3.6,4.,1.,col);}
                }
                1=>{
                    ui.outline(11.,cy-7.,20.,14.,3.,1.4,col);
                    ui.line(12.,cy-2.,30.,cy-2.,1.2,col);
                    ui.circle(26.,cy-4.5,0.8,col);
                }
                2=>{
                    ui.outline(11.,cy-8.,20.,14.,3.,1.4,col);
                    ui.line(21.,cy+6.,21.,cy+9.,1.4,col);
                    ui.line(16.,cy+9.,26.,cy+9.,1.4,col);
                }
                _=>ui.glyph(21.,cy,'\u{E713}',18.,col),
            }
            ui.text_mid(42.,cy,t(name),14.,if current{600}else{450},white(if current{255}else{225}),SIDE_W-48.);
            sy+=44.;
        }
        if due {
            let msg = t("Restart Dock to apply the menu bar, widgets and Alt+Tab changes.");
            let mh = ui.wrapped_lines(msg, 11.5, 400, SIDE_W - 8.0).len() as f32 * ui.line_h(11.5, 400);
            ui.text_wrap(4.0, bottom - 40.0 - mh - 8.0, msg, 11.5, 400, white(0xD9), SIDE_W - 8.0);
            button(ui, ID_RESTART, 0.0, bottom - 30.0, SIDE_W, t("Restart Dock"), true);
        }

        // the page
        let x=SIDE_W+COL_GAP;
        let pw=cw-x;
        if let Some(ed)=self.editor.as_mut(){
            ed.draw(ui,x,pw);
            return bottom;
        }
        let captions=["Dock behavior, apps and motion","Status items and system controls","Window groups, widgets and weather","Language, search and shortcuts","One material across your desktop","Choose what appears on the right"];
        ui.text_mid(x+5.,19.,t(PANES[self.pane]),23.,700,white(250),pw);
        ui.text_mid(x+6.,47.,t(captions[self.pane]),12.5,400,(203,215,237,195),pw);
        if self.pane==0 {action(ui,9102,x+pw-244.,6.,244.,'\u{E8B5}',"Import taskbar pins",false);}
        let stage_options = self.pane == 2 && self.cfg.stage_manager;
        let mut y=if self.pane==0 || stage_options {68.}else{76.};
        for (title, mut rows) in pane_groups(self.pane, &self.cfg) {
            if rows.iter().any(|row|matches!(row,Row::Switch(Key::ClaudeOAuth,_))) && self.cfg.claude_usage_oauth && !self.claude_login{
                rows.push(Row::Note("no Claude Code login"));
            }
            if self.pane==4 && title.is_empty(){
                let half=(pw-12.)/2.;
                action(ui,117,x,y,half,'\u{E713}',if self.advanced{"Hide adjustments"}else{"Fine tune"},false);
                action(ui,118,x+half+12.,y,half,'\u{E777}',"Restore glass",false);
                y+=50.;
                if !self.advanced{continue;}
            }
            let gap = if self.pane == 0 { 10. } else if stage_options && title != "Widgets" { 10. } else { 18. };
            y = self.group(ui, x, y, pw, title, &rows) + gap;
            if matches!(rows.first(),Some(Row::Switch(Key::Widgets,_))) && self.cfg.desktop_widgets && self.started[1] {
                action(ui,ID_WIDGETS,x,y-10.,pw,'\u{E70F}',"Edit Widgets…",false);
                y+=48.;
            }
        }
        let bw=(pw-12.)/2.;
        match self.pane{
            2=>{
                ui.text(x+6.,y,t("Quick actions"),12.5,600,(207,220,242,211),pw);
                y+=22.;
                action(ui,ID_OVERVIEW,x,y,bw,'\u{E7C4}',"Mission Control",false);
                action(ui,ID_NOTICES,x+bw+12.,y,bw,'\u{EA8F}',"Notification Center",false);
                y+=48.;
            }
            3=>{
                ui.text(x+6.,y,&format!("MacDock  {}",crate::update::VERSION),12.5,600,(207,220,242,211),pw);
                y+=22.;
                action(ui,ID_CHECK,x,y,bw,'\u{E895}',"Check for updates",false);
                y+=48.;
                action(ui,119,x+bw+12.,y-48.,bw,'\u{E735}',"Star on GitHub",false);
                if !due{action(ui,ID_RESTART,x,y,bw,'\u{E72C}',"Restart Dock",false);}
                let bx=if due{x}else{x+bw+12.};
                if self.confirm_reset{
                    button_red(ui,ID_RESET_ALL,bx,y+5.,bw,t("Click again to reset"));
                }else{
                    action(ui,ID_RESET_ALL,bx,y,bw,'\u{E777}',"Reset to Defaults",true);
                }
                y+=48.;
            }
            _=>{}
        }
        debug_assert!(y<=bottom,"Settings page {} exceeds its layout: {y}",self.pane);
        bottom
    }

    fn press(&mut self, id: u32, fx: f32) {
        self.slide(id, fx, false);
    }

    fn drag(&mut self, id: u32, fx: f32) {
        self.slide(id, fx, false);
    }

    fn release(&mut self, id: u32, fx: f32) {
        self.slide(id, fx, true);
    }

    fn click_at(&mut self, id: u32, fx: f32, owner: HWND, anchor: (i32, i32)) -> Cmd {
        if self.editor.is_some(){
            if id==editor::DONE {self.editor=None;return Cmd::None;}
            if id==editor::TAP {
                push(Ev::Settings(Change::Quick(Edit::Tap,owner,anchor)));
                return Cmd::None;
            }
            if let Some(i)=editor::index(id) {
                push(Ev::Settings(Change::Quick(Edit::Pick(i),owner,anchor)));
                return Cmd::None;
            }
        }
        if matches!(id,9100|9101) {
            crate::push(crate::Ev::Settings(Change::Quick(if id==9100{Edit::Trigger}else{Edit::Open},owner,anchor)));
            return Cmd::None;
        }
        let (key, options): (Key, Vec<&str>) = match id {
            ID_LANGUAGE => (Key::Language, LANGUAGES.iter().map(|&(_, name)| t(name)).collect()),
            ID_DOCK_POS => (Key::DockPosition, POS_NAMES.iter().copied().map(t).collect()),
            ID_FONT => (Key::InterfaceFont, (0..crate::gfx::interface_fonts().len()).map(font_name).collect()),
            _ if id == ID_CHOICE + 10 * CHOICES.iter().position(|&k| k == Key::DockTintColor).unwrap() as u32 + TINT_CUSTOM as u32 => {
                if let Some(rgb) = pick_colour(owner, config::tint_rgb(&self.cfg.dock_tint_color).unwrap_or((10, 132, 255))) {
                    self.set(Key::DockTintColor, CUSTOM_RGB + ((rgb.0 as u32) << 16 | (rgb.1 as u32) << 8 | rgb.2 as u32) as f64, true);
                }
                return Cmd::None;
            }
            _ => return self.click(id, fx),
        };
        let selected = self.value(key) as usize;
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return Cmd::None };
            for (index, name) in options.iter().enumerate() {
                let label = crate::shell::wide(name);
                let flags = if index == selected { MF_STRING | MF_CHECKED } else { MF_STRING };
                if AppendMenuW(menu, flags, index + 1, PCWSTR(label.as_ptr())).is_err() {
                    let _ = DestroyMenu(menu);
                    return Cmd::None;
                }
            }
            let mut flags = TPM_RETURNCMD | TPM_NONOTIFY;
            let mut y = anchor.1;
            if id == ID_FONT {
                let dpi = GetDpiForWindow(owner).max(96);
                let monitor = MonitorFromPoint(POINT { x: anchor.0, y }, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                let height = if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                    let (edge, height, upwards) = font_menu_layout(y, mi.rcWork.top, mi.rcWork.bottom, dpi);
                    y = edge;
                    if upwards { flags |= TPM_BOTTOMALIGN; }
                    height
                } else {
                    280 * dpi / 96
                };
                let info = MENUINFO { cbSize: std::mem::size_of::<MENUINFO>() as u32, fMask: MIM_MAXHEIGHT, cyMax: height, ..Default::default() };
                if SetMenuInfo(menu, &info).is_err() {
                    let _ = DestroyMenu(menu);
                    return Cmd::None;
                }
            }
            let choice = TrackPopupMenu(menu, flags, anchor.0, y, 0, owner, None).0;
            let _ = DestroyMenu(menu);
            if choice > 0 {
                self.set(key, (choice - 1) as f64, true);
            }
        }
        Cmd::None
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        // a second click on Reset to Defaults confirms it; anything else in between cancels
        let confirming = std::mem::take(&mut self.confirm_reset);
        match id {
            117=>self.advanced=!self.advanced,
            118=>self.set(Key::GlassStyle,0.,true),
            119=>crate::support::open(),
            9102=>push(Ev::Settings(Change::ImportPins)),
            ID_RESET_ALL if !confirming => self.confirm_reset = true,
            ID_RESET_ALL => {
                for (k, v) in defaults_differing(&self.cfg) {
                    apply(&mut self.cfg, k, v);
                }
                crate::i18n::set(&self.cfg.language);
                push(Ev::Settings(Change::ResetAll));
            }
            ID_CLOSE => return Cmd::Close,
            ID_MIN => return Cmd::Minimize,
            ID_ZOOM => return Cmd::Zoom,
            ID_CHECK => crate::update::check(true),
            ID_RESTART => push(Ev::Settings(Change::Restart)),
            _ if (ID_PANE..ID_PANE + PANES.len() as u32).contains(&id) => {self.editor=None;self.pane = (id - ID_PANE) as usize;},
            ID_OVERVIEW => crate::overview::open(),
            ID_NOTICES => push(Ev::Notices),
            ID_WIDGETS if self.cfg.desktop_widgets && self.started[1] => push(Ev::Settings(Change::EditWidgets(usize::MAX))),
            _ if (ID_CHOICE..ID_CHOICE + 10 * CHOICES.len() as u32).contains(&id) => {
                let offset = id - ID_CHOICE;
                self.set(CHOICES[(offset / 10) as usize], (offset % 10) as f64, true)
            }
            _ => {
                if let Some(k) = Self::key_of(id).filter(|&k| Self::range(k).is_none()) {
                    let v = if self.value(k) >= 0.5 { 0.0 } else { 1.0 };
                    self.set(k, v, true);
                }
            }
        }
        Cmd::None
    }
}

/// The Windows colour picker, opened on `start`; the picked colour, or None when cancelled.
fn pick_colour(owner: HWND, start: (u8, u8, u8)) -> Option<(u8, u8, u8)> {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CHOOSECOLORW, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT};
    thread_local! {
        // the picker's 16 custom colour slots, kept while MacDock runs
        static SLOTS: std::cell::RefCell<[COLORREF; 16]> = const { std::cell::RefCell::new([COLORREF(0xFFFFFF); 16]) };
    }
    let bgr = |(r, g, b): (u8, u8, u8)| COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16);
    SLOTS.with(|slots| {
        let mut slots = slots.borrow_mut();
        let mut cc = CHOOSECOLORW {
            lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: owner,
            rgbResult: bgr(start),
            lpCustColors: slots.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
            ..Default::default()
        };
        unsafe { ChooseColorW(&mut cc) }.as_bool().then(|| {
            let c = cc.rgbResult.0;
            ((c & 0xFF) as u8, (c >> 8 & 0xFF) as u8, (c >> 16 & 0xFF) as u8)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_colour_from_the_picker() {
        let mut c = Config::default();
        assert!(apply(&mut c, Key::DockTintColor, CUSTOM_RGB + 0x12AB34 as f64));
        assert_eq!((c.dock_tint.as_str(), c.dock_tint_color.as_str()), ("color", "#12AB34"));
        assert_eq!(value_of(&c, Key::DockTintColor), TINT_CUSTOM as f64);
        assert!(!apply(&mut c, Key::DockTintColor, TINT_CUSTOM as f64), "Custom… alone changes nothing");
        assert!(apply(&mut c, Key::DockTintColor, 1.0));
        assert_eq!(c.dock_tint_color, "purple");
    }

    #[test]
    fn switches_toggle_and_sliders_clamp() {
        let mut c = Config::default();
        assert!(apply(&mut c, Key::SecondaryDocks, 0.0));
        assert!(!c.secondary_docks);
        assert!(apply(&mut c, Key::SecondaryDocks, 1.0));
        assert!(c.secondary_docks);
        assert!(!c.hide_maximized);
        assert!(apply(&mut c, Key::HideMaximized, 1.0));
        assert!(c.hide_maximized && !c.auto_hide);
        assert_eq!(value_of(&c, Key::HideMaximized), 1.);
        assert!(apply(&mut c, Key::AutoHide, 1.0));
        assert!(c.auto_hide);
        assert!(!apply(&mut c, Key::AutoHide, 1.0));
        apply(&mut c, Key::GenieMs, 99999.0);
        assert_eq!(c.genie_ms, config::GENIE_MS.1);
        apply(&mut c, Key::IconSize, 47.6);
        assert_eq!(c.icon_size, 48.0);
        assert!(apply(&mut c, Key::Language, 2.0));
        assert_eq!(c.language, "id");
        assert!(apply(&mut c, Key::Language, 3.0));
        assert_eq!(c.language, "zh-CN");
        c.reduce_motion = true;
        reset_animations(&mut c);
        assert!(!c.reduce_motion);
        assert_eq!(c.genie_ms, 500.0);
    }

    #[test]
    fn font_menu_fits_the_work_area() {
        assert_eq!(font_menu_layout(100, 0, 900, 96), (100, 280, false));
        assert_eq!(font_menu_layout(830, 0, 900, 96), (804, 280, true));
        assert_eq!(font_menu_layout(-90, -400, 0, 144), (-129, 259, true));
        assert_eq!(font_menu_layout(140, 0, 300, 96), (140, 152, false));
    }

    #[test]
    fn glass_and_size_controls_round_trip(){
        let mut c=Config::default();
        for n in 0..5 {
            apply(&mut c,Key::GlassStyle,n as f64);
            assert_eq!(c.glass,MATERIALS[n]);
            assert_eq!(value_of(&c,Key::GlassStyle),n as f64);
        }
        apply(&mut c,Key::Glow,420.);
        assert_eq!(c.glass[4],100);
        apply(&mut c,Key::IconSize,200.);
        assert_eq!(c.icon_size,128.);
        assert!(Settings::slider_of(id_of(Key::IconSize)).is_some());
        assert!(Settings::slider_of(id_of(Key::Glow)).is_some());
    }
    #[test]
    fn reset_all_brings_every_setting_back() {
        let mut c = Config::default();
        assert!(defaults_differing(&c).is_empty());
        c.pinned = vec!["x.exe".into()];
        apply(&mut c, Key::IconSize, 80.0);
        apply(&mut c, Key::WindowFan, 0.0);
        apply(&mut c, Key::Language, 2.0);
        apply(&mut c, Key::ReduceMotion, 1.0);
        let diff = defaults_differing(&c);
        assert_eq!(diff.len(), 4);
        assert!(diff.iter().any(|(k,_)|*k==Key::IconSize));
        for (k, v) in diff {
            apply(&mut c, k, v);
        }
        assert!(defaults_differing(&c).is_empty());
        assert_eq!(c.pinned, vec!["x.exe".to_string()]); // not a setting of this window
    }

    #[test]
    fn dock_gap_rounds_and_clamps() {
        let shown=|c:&Config|pane_groups(0,c).iter().flat_map(|(_,rows)|rows)
            .any(|r|matches!(r,Row::Slider(Key::DockGap,..)));
        let mut cfg=Config::default();
        assert!(shown(&cfg));
        assert!(Settings::slider_of(id_of(Key::DockGap)).is_some());
        cfg.dock_position="right".into();
        assert!(!shown(&cfg));
        let mut c = Config::default();
        assert_eq!(c.dock_gap, 5.0, "use the calibrated bottom inset");
        assert!(apply(&mut c, Key::DockGap, 0.4));
        assert_eq!(c.dock_gap, 0.0);
        assert!(apply(&mut c, Key::DockGap, 99.0));
        assert_eq!(c.dock_gap, config::DOCK_GAP.1);
    }

    #[test]
    fn four_pages_route_every_switch(){
        let mut c=Config::default();
        c.stage_manager=true; c.menu_bar=true; c.ai_usage=true; c.app_switcher=true;
        let mut seen=Vec::new();
        for (page,count) in [13,9,4,6,0,4].into_iter().enumerate(){
            let before=seen.len();
            for (_,rows) in pane_groups(page,&c){
                for row in rows{
                    if let Row::Switch(k,_)=row{
                        assert!(!seen.contains(&k),"{k:?}");
                        assert_eq!(Settings::key_of(id_of(k)),Some(k));
                        let mut copy=c.clone();
                        let next=1.-value_of(&copy,k);
                        assert!(apply(&mut copy,k,next),"{k:?}");
                        assert_eq!(value_of(&copy,k),next);
                        assert_eq!(restart_state(&copy)!=restart_state(&c),needs_restart(k));
                        seen.push(k);
                    }
                }
            }
            assert_eq!(seen.len()-before,count);
        }
        assert_eq!(seen.len(),36); // Win is now a segmented choice.
        for key in [Key::Stage,Key::MenuBar,Key::AiUsage,Key::Switcher]{
            apply(&mut c,key,0.);
        }
        for page in 0..6{
            for (_,rows) in pane_groups(page,&c){
                assert!(!rows.iter().any(|r|matches!(r,Row::Switch(Key::StageSidebar|Key::StageIconsOnly|Key::BatteryPct|Key::AiUsage|Key::ClaudeOAuth|Key::TrayIcons|Key::MenuBarFullscreen|Key::AltBacktick|Key::PerWindow|Key::ThisScreen,_))));
            }
        }
    }
    #[test]
    #[ignore = "offscreen settings layout in all supported languages"]
    fn stage_preview_switch_fits_with_the_widget_editor() {
        for lang in ["en", "zh-CN", "id"] {
            crate::i18n::set(lang);
            for sidebar in [false, true] {
                let mut c = Config::default();
                c.stage_manager = true;
                c.stage_sidebar = sidebar;
                c.desktop_widgets = true;
                let mut s = Settings::new(&c);
                s.pane = 2;
                for dpi in [1., 1.5, 2.] {
                    let (_, spots) = crate::flyout::pointer_preview(&mut s, dpi, None, None);
                    for id in [id_of(Key::StageIconsOnly), ID_WIDGETS, ID_OVERVIEW, ID_NOTICES] {
                        assert!(spots.iter().any(|a| a.id == id && a.y+a.h <= TITLE_H+14.+PANE_H));
                    }
                    for (i,a) in spots.iter().enumerate() {
                        for b in &spots[i+1..] {
                            assert!(a.x+a.w<=b.x+0.01 || b.x+b.w<=a.x+0.01 || a.y+a.h<=b.y+0.01 || b.y+b.h<=a.y+0.01);
                        }
                    }
                }
            }
        }
        crate::i18n::set("en");
    }

    #[test]
    fn precipitation_menu_matches_settings() {
        let mut c = Config::default();
        for n in [1,2,3,0] {
            assert!(apply(&mut c,Key::Snow,n as f64));
            assert_eq!(c.precipitation,EFFECTS[n]);
            assert_eq!(c.snow,n!=3);
        }
        for p in 0..PANES.len() {
            for (_,rows) in pane_groups(p,&c) {
                for row in rows {
                    assert!(!matches!(row,Row::Swatches(..)|Row::Dropdown(Key::InterfaceFont)));
                }
            }
        }
    }

    #[test]
    fn every_key_has_an_id() {
        for (i, k) in ALL.iter().enumerate() {
            assert_eq!(id_of(*k), i as u32 + 1);
            assert_eq!(Settings::key_of(i as u32 + 1), Some(*k));
        }
        assert!(ALL.len() < ID_RESTART as usize);
    }

    /// Render the window to target/settings.png and settings_id.png (cargo test snapshot -- --ignored).
    #[test]
    fn editor_dispatch() {
        let mut s=Settings::new(&Config::default());
        s.quick_editor(Editor::new(std::array::from_fn(|i|if i==7{None}else{Some((i.to_string(),None))})));
        let event=||crate::EVENTS.with(|q|q.borrow_mut().pop());
        s.drop_on(9150,9152);
        assert!(matches!(event(),Some(Ev::Settings(Change::Quick(Edit::Move(0,2),_,_)))));
        s.drop_on(9150,9157);
        assert!(matches!(event(),Some(Ev::Settings(Change::Quick(Edit::Move(0,7),_,_)))));
        s.drop_on(9157,9152);
        s.drop_on(9150,editor::DONE);
        s.drop_on(9150,9150);
        s.right_click(9157);
        s.app_drop(9150,"D:/not-an-app.txt".into());
        assert!(event().is_none());
        s.right_click(9152);
        assert!(matches!(event(),Some(Ev::Settings(Change::Quick(Edit::Set(2,path),_,_))) if path.is_empty()));
        s.drop_on(9153,9161);
        assert!(matches!(event(),Some(Ev::Settings(Change::Quick(Edit::Set(3,path),_,_))) if path.is_empty()));
        s.click_at(editor::TAP,0.,HWND::default(),(0,0));
        assert!(matches!(event(),Some(Ev::Settings(Change::Quick(Edit::Tap,_,_)))));
        s.click_at(9157,0.,HWND::default(),(0,0));
        assert!(matches!(event(),Some(Ev::Settings(Change::Quick(Edit::Pick(7),_,_)))));
        s.app_drop(9157,std::env::current_exe().unwrap().to_string_lossy().to_string());
        assert!(matches!(event(),Some(Ev::Settings(Change::Quick(Edit::Set(7,_),_,_)))));
        assert!(matches!(s.escape(),Cmd::None));
        assert!(!s.editing_apps());
        assert!(matches!(s.escape(),Cmd::Close));
    }

    #[test]
    #[ignore]
    fn editor_snapshot() {
        use windows::Win32::System::Com::*;
        let _=unsafe{CoInitializeEx(None,COINIT_APARTMENTTHREADED)};
        crate::i18n::set("zh-CN");
        crate::gfx::load_fonts();
        let mut cfg=Config::default();
        let path=std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("MacDock-Preview-V2/config.json");
        if let Ok(text)=std::fs::read_to_string(path){
            if let Ok(v)=serde_json::from_str::<serde_json::Value>(&text){
                cfg.quick=crate::dock::quick::Prefs::read(v["QuickSwitcher"].clone());
            }
        }
        let mut s=Settings::new(&cfg);
        let mut d=crate::dock::Dock::new(HWND::default(),cfg,crate::display::Display::primary());
        s.quick_editor(crate::dock::quick::editor_slots(&mut d));
        for dpi in [1.,1.25,1.5,2.]{
            let (_,spots)=crate::flyout::pointer_preview(&mut s,dpi,None,None);
            assert_eq!(spots.iter().filter(|p|editor::index(p.id).is_some()).count(),8);
            for (i,a) in spots.iter().enumerate(){
                for b in &spots[i+1..]{
                    assert!(a.x+a.w<=b.x+0.01 || b.x+b.w<=a.x+0.01 || a.y+a.h<=b.y+0.01 || b.y+b.h<=a.y+0.01,"overlap {} {}",a.id,b.id);
                }
            }
        }
        let (w,h,px)=crate::flyout::snapshot(&mut s,1.25);
        assert!(crate::gfx::save_png("target/quick-editor.png",w,h,&px));
    }

    #[test]
    #[ignore]
    fn rendered_controls_dispatch() {
        let mut c=Config::default();
        c.stage_manager=true; c.menu_bar=true; c.ai_usage=true; c.app_switcher=true; c.desktop_widgets=true;
        let mut s=Settings::new(&c);
        s.advanced=true;
        for page in 0..6{
            s.click(ID_PANE+page,0.);
            assert_eq!(s.pane,page as usize);
            let (_,spots)=crate::flyout::pointer_preview(&mut s,1.25,None,None);
            for (i,a) in spots.iter().enumerate(){
                for b in &spots[i+1..]{
                    assert!(a.x+a.w<=b.x+0.01 || b.x+b.w<=a.x+0.01 || a.y+a.h<=b.y+0.01 || b.y+b.h<=a.y+0.01,
                        "overlapping controls {} and {}",a.id,b.id);
                }
            }
            let hit=|id|assert_eq!(spots.iter().filter(|p|p.id==id && p.w>0. && p.h>0. && p.y+p.h<TITLE_H+14.+PANE_H).count(),1,"page {page} id {id}");
            for (_,rows) in pane_groups(s.pane,&c){
                for row in rows{
                    if let Row::Switch(k,_)=row{
                        hit(id_of(k));
                        for want in [1.-value_of(&c,k),value_of(&c,k)]{
                            s.click(id_of(k),0.);
                            assert_eq!(s.value(k),want);
                            let event=crate::EVENTS.with(|q|q.borrow_mut().pop());
                            assert!(matches!(event,Some(Ev::Settings(Change::Set(key,n,true))) if key==k && n==want));
                        }
                    }
                }
            }
            if page==0{
                hit(9102);
                let base=ID_CHOICE+10*CHOICES.iter().position(|&k|k==Key::DockPosition).unwrap() as u32;
                for i in [0u32,2,1]{
                    hit(base+i);
                    s.click(base+i,0.);
                    assert_eq!(s.cfg.dock_position,config::POSITIONS[i as usize]);
                    assert!(matches!(crate::EVENTS.with(|q|q.borrow_mut().pop()),Some(Ev::Settings(Change::Set(Key::DockPosition,v,true))) if v==i as f64));
                }
            }
            if page==2{
                for id in [9100,9101,ID_WIDGETS,ID_OVERVIEW,ID_NOTICES,ID_CHOICE,ID_CHOICE+1,ID_CHOICE+2,ID_CHOICE+3]{hit(id);}
            }
            if page==3{
                for id in [ID_CHECK,ID_RESTART,ID_RESET_ALL,ID_LANGUAGE]{hit(id);}
            }
        }
    }
    #[test]
    #[ignore]
    fn snapshot() {
        for (lang, file) in [("en", "settings"), ("id", "settings_id"), ("zh-CN", "settings_zh_cn")] {
            crate::i18n::set(lang);
            let mut s = Settings::new(&Config::default());
            s.cfg.menu_bar=true; s.cfg.ai_usage=true; s.cfg.stage_manager=true; s.cfg.stage_sidebar=true;
            s.cfg.language = lang.into();
            let (w, h, px) = crate::flyout::snapshot(&mut s, 1.25);
            let path = format!(r"{}\target\{file}.png", env!("CARGO_MANIFEST_DIR"));
            assert!(crate::gfx::save_png(&path, w, h, &px));
            for pane in 1..PANES.len() {
                s.pane = pane; s.advanced=true;
                let (w,h,px) = crate::flyout::snapshot(&mut s,1.25);
                assert!(crate::gfx::save_png(&format!("{path}.{pane}.png"),w,h,&px));
            }
            s.pane = 0;
            if crate::gfx::interface_fonts().len() > 1 {
                assert!(apply(&mut s.cfg, Key::InterfaceFont, 1.0));
                crate::gfx::set_interface_font(&s.cfg.interface_font);
                assert_eq!(crate::gfx::ui_face(), s.cfg.interface_font);
                let (_, _, alternate) = crate::flyout::snapshot(&mut s, 1.25);
                assert_ne!(alternate.as_slice(), px.as_slice(), "font selection should repaint Settings");
                crate::gfx::set_interface_font("auto");
            }
        }
        crate::i18n::set("en");
    }
}
