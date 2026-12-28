//! Optional radial app picker. Only the overlay owns a timer, only during a gesture/fade.
use super::{best_pinned_match, groups, Dock, Item};
use crate::{gfx, shell, stage};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    f32::consts::{FRAC_PI_4, TAU},
    time::Instant,
};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Transform};
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::*,
    },
};

const BEGIN: u32 = WM_APP + 871;
const END: u32 = BEGIN + 1;
const CANCEL: u32 = BEGIN + 2;
const HOT: i32 = 742;
const SCROLL: u32 = BEGIN + 3;
const TAP: u32 = BEGIN + 4;
const RAW_END: u32 = BEGIN + 5;
const PICK: u32 = BEGIN + 6;
use std::sync::atomic::{AtomicIsize, Ordering};
static SCROLL_OWNER: AtomicIsize = AtomicIsize::new(0);
static HELD: AtomicIsize = AtomicIsize::new(0);
static PINNED: AtomicIsize = AtomicIsize::new(0);
// The listener never waits on the UI thread. A fast return to center cancels
// even if it happened entirely between two animation frames.
fn is_tap(still: bool, origin: POINT, p: POINT, start: u32, end: u32) -> bool {
    still && near(origin, p) && end.wrapping_sub(start) <= 165
}
fn should_pin_on_release(
    msg: u32,
    is_side: bool,
    already_pinned: bool,
    selected: Option<usize>,
    moved: bool,
    shown: bool,
    tap_previous: bool,
) -> bool {
    msg != PICK
        && is_side
        && !already_pinned
        && selected.is_none()
        && !moved
        && shown
        && !(msg == TAP && tap_previous)
}
unsafe extern "system" fn keyboard_scroll(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if c >= 0 && w.0 as u32 == WM_MOUSEWHEEL {
        let h = SCROLL_OWNER.load(Ordering::Relaxed);
        let e = &*(l.0 as *const MSLLHOOKSTRUCT);
        if h != 0
            && e.flags & LLMHF_INJECTED == 0
            && PostMessageW(
                HWND(h as _),
                SCROLL,
                WPARAM((e.mouseData >> 16) as i16 as usize),
                LPARAM(0),
            )
            .is_ok()
        {
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), c, w, l)
}
thread_local! {
    static PRESS:Cell<(POINT,u32,bool)>=Cell::new((POINT::default(),0,false));
    static EAT_BTN:Cell<u8>=const{Cell::new(0)};
}
fn pack(p: POINT) -> usize {
    (p.x as u32 as usize) | ((p.y as u32 as usize) << 32)
}
fn unpack(v: usize) -> POINT {
    POINT {
        x: v as i32,
        y: (v >> 32) as i32,
    }
}
fn near(p: POINT, q: POINT) -> bool {
    p.x.abs_diff(q.x) <= 8 && p.y.abs_diff(q.y) <= 8
}
const KEYS: [&str; 7] = [
    "Off",
    "Ctrl + Shift + F9",
    "Ctrl + Shift + Q",
    "Ctrl + Alt + F8",
    "Ctrl + Shift + Space",
    "XButton1",
    "XButton2",
];
fn tr(en: &'static str, zh: &'static str) -> &'static str {
    if crate::i18n::lang() == crate::i18n::Lang::ZhCn {
        zh
    } else {
        en
    }
}
pub fn label(k: u8) -> &'static str {
    match k {
        5 => tr("Mouse side 1", "鼠标侧键 1"),
        6 => tr("Mouse side 2", "鼠标侧键 2"),
        _ => KEYS.get(k as usize).copied().unwrap_or("Off"),
    }
}
fn binding(k: u8) -> (HOT_KEY_MODIFIERS, u32) {
    (
        MOD_CONTROL | MOD_NOREPEAT | if k == 3 { MOD_ALT } else { MOD_SHIFT },
        match k {
            1 => VK_F9.0 as u32,
            2 => b'Q' as u32,
            3 => VK_F8.0 as u32,
            4 => VK_SPACE.0 as u32,
            5 => VK_XBUTTON1.0 as u32,
            6 => VK_XBUTTON2.0 as u32,
            _ => 0,
        },
    )
}
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Prefs {
    pub trigger: u8,
    tap: bool,
    slots: Option<[String; 8]>,
}
fn valid(spec: &str) -> bool {
    let s = spec.to_lowercase();
    !s.contains(['"', '\r', '\n', '\0'])
        && ((s.starts_with("shell:appsfolder\\") && s.len() > 17)
            || (std::path::Path::new(spec).is_absolute()
                && (s.ends_with(".exe") || s.ends_with(".lnk"))))
}
impl Prefs {
    pub fn read(v: Value) -> Self {
        let trigger = v["trigger"]
            .as_u64()
            .filter(|&k| k < KEYS.len() as u64)
            .unwrap_or(0) as u8;
        let slots = v["apps"].as_array().map(|a| {
            std::array::from_fn(|i| {
                a.get(i)
                    .and_then(Value::as_str)
                    .filter(|s| valid(s))
                    .unwrap_or_default()
                    .to_owned()
            })
        });
        Self {
            trigger,
            slots,
            tap: v["tap_previous"].as_bool().unwrap_or(false),
        }
    }
    pub fn json(&self) -> Value {
        json!({"trigger":self.trigger,"apps":self.slots,"tap_previous":self.tap})
    }
    fn seed(&mut self, pins: &[String]) -> &mut [String; 8] {
        self.slots.get_or_insert_with(|| {
            let mut it = pins.iter().filter(|s| valid(s));
            std::array::from_fn(|_| it.next().cloned().unwrap_or_default())
        })
    }
}
fn assign(slots: &mut [String; 8], i: usize, s: String) {
    if !s.is_empty() {
        if let Some(j) = slots.iter().position(|t| shell::eq_ic(t, &s)) {
            slots.swap(i, j);
            return;
        }
    }
    slots[i] = s;
}
fn popup(h: HWND, at: (i32, i32), options: &[String], selected: Option<usize>) -> Option<usize> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, text) in options.iter().enumerate() {
            let label = shell::wide(&text.replace('&', "&&"));
            let flags = if Some(i) == selected {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            if AppendMenuW(menu, flags, i + 1, PCWSTR(label.as_ptr())).is_err() {
                let _ = DestroyMenu(menu);
                return None;
            }
        }
        let n = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.0, at.1, 0, h, None).0;
        let _ = DestroyMenu(menu);
        (n as usize).checked_sub(1).filter(|i| *i < options.len())
    }
}
fn message(h: HWND, s: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe {
        MessageBoxW(
            h,
            PCWSTR(shell::wide(s).as_ptr()),
            w!("Quick Switcher"),
            style,
        )
    }
}
pub fn stage_blocked(h: HWND) {
    message(
        h,
        tr(
            "Turn off Quick Switcher in Dock settings first.",
            "请先在「程序坞 → 快捷应用轮盘」将触发方式设为关闭。",
        ),
        MB_OK,
    );
}
fn conflict(h: HWND) {
    message(
        h,
        tr(
            "Trigger unavailable. Choose another shortcut.",
            "触发键已被占用或不可用，请换一个。",
        ),
        MB_OK | MB_ICONWARNING,
    );
}
#[path = "quick_editor.rs"]
pub(crate) mod editor;
use editor::Edit;

pub fn editor_slots(d: &mut Dock) -> editor::Editor {
    let mut editor = editor_apps(d);
    editor.tap = d.cfg.quick.tap;
    editor
}
// A deleted desktop link is not a durable app identity. Only recover an
// exact, unambiguous packaged app; never guess an executable from a title.
fn registered_target<'a>(title: &str, apps: &'a [(String, String)]) -> Option<&'a str> {
    let mut matches = apps.iter().filter(|(name, _)| shell::eq_ic(name, title));
    let spec = matches.next()?.1.as_str();
    let id = spec.strip_prefix("shell:AppsFolder\\")?;
    let (package, app) = id.split_once('!')?;
    (package.contains('_') && !app.is_empty() && !id.contains(['\\','/',':'])
        && valid(spec) && matches.all(|(_, other)| shell::eq_ic(spec, other))).then_some(spec)
}

#[derive(Default)]
struct SlotIcons(Option<Vec<(String,String)>>);
impl SlotIcons {
    fn item(&mut self, dock: &mut Dock, spec: &str) -> Item {
        let path = std::path::Path::new(spec);
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk")) {
            return dock.pinned_item(spec);
        }
        let title = path.file_stem().and_then(|n| n.to_str()).unwrap_or("");
        if matches!(path.try_exists(), Ok(false)) && !title.is_empty() {
            let apps = self.0.get_or_insert_with(crate::launchpad::registered_apps);
            if let Some(target) = registered_target(title, apps) {
                return dock.pinned_item(target);
            }
        }
        let mut item = dock.pinned_item(spec);
        if item.name.is_empty() || item.name == spec { item.name = title.to_owned(); }
        // Prefer the target's own artwork but keep the link and its arguments for launch.
        let source = item.aumid.as_ref().filter(|id| id.contains('!'))
            .map(|id| format!("shell:AppsFolder\\{id}"))
            .or_else(|| item.exe.clone().filter(|e| e.to_ascii_lowercase().ends_with(".exe")
                && !e.to_ascii_lowercase().ends_with("\\explorer.exe")));
        if let Some(src) = source {
            if let Some(icon) = dock.app_icon(&item.key, &src, item.exe.as_deref()) {
                item.icon = Some(icon);
            }
        }
        item
    }
}

#[test]
fn slot_recovery_is_exact_and_unique() {
    let mut apps = vec![("画图".into(),r"shell:AppsFolder\Example_123!App".into())];
    assert_eq!(registered_target("画图", &apps),Some(apps[0].1.as_str()));
    assert_eq!(registered_target("画", &apps),None);
    apps.push(("画图".into(),r"shell:AppsFolder\Other_456!App".into()));
    assert_eq!(registered_target("画图", &apps),None);
    apps.truncate(1);
    apps[0].1 = r"shell:AppsFolder\C:\unknown.exe".into();
    assert_eq!(registered_target("画图", &apps),None);
}

#[test]
#[ignore = "requires Windows Paint installed"]
fn missing_paint_icon() {
    unsafe {
        use windows::Win32::System::Com::*;
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let mut d = Dock::new(HWND::default(), crate::config::Config::default(), crate::display::Display::primary());
    let apps=crate::launchpad::registered_apps();
    let (name, spec)=apps.iter().find(|(_,s)| s.eq_ignore_ascii_case(r"shell:AppsFolder\Microsoft.Paint_8wekyb3d8bbwe!App")).unwrap();
    let link=std::env::temp_dir().join("missing-fixture").join(format!("{name}.lnk"));
    let item=SlotIcons::default().item(&mut d, link.to_str().unwrap());
    assert_eq!(item.launch.as_ref(),Some(spec));
    let pm=item.icon.unwrap();
    assert!(pm.data().chunks_exact(4).any(|p| p[3]>128));
    assert!(gfx::save_png("target/paint-slot.png",pm.width(),pm.height(),pm.data()));
}

fn editor_apps(d: &mut Dock) -> editor::Editor {
    let mut prefs = d.cfg.quick.clone();
    if let Some(ready) = STATE.with(|state| {
        let guard = state.borrow();
        let wheel = guard.as_ref()?;
        Some(editor::Editor::new(wheel.indices.map(|index| {
            let item = wheel.pins.get(index?)?;
            Some((item.name.clone(), item.icon.clone()))
        })))
    }) {
        return ready;
    }
    let apps = prefs.seed(&d.cfg.pinned);
    let mut icons = SlotIcons::default();
    editor::Editor::new(std::array::from_fn(|i| {
        if !valid(&apps[i]) {
            return None;
        }
        let item = icons.item(d, &apps[i]);
        Some((item.name, item.icon))
    }))
}

pub fn edit(d: &mut Dock, op: Edit, h: HWND, at: (i32, i32)) {
    let mut prefs = d.cfg.quick.clone();
    let slots = prefs.seed(&d.cfg.pinned);
    match op {
        Edit::Open => return,
        Edit::Tap => {
            d.cfg.quick.tap = !d.cfg.quick.tap;
            STATE.with(|s| {
                if let Some(w) = s.borrow_mut().as_mut() {
                    w.tap = d.cfg.quick.tap;
                }
            });
            d.persist();
            return;
        }
        Edit::Move(a, b) => {
            if a >= 8 || b >= 8 || a == b || slots[a].is_empty() {
                return;
            }
            slots.swap(a, b);
        }
        Edit::Set(i, s) => {
            if i >= 8 || (!s.is_empty() && (!valid(&s) || !std::path::Path::new(&s).is_file())) {
                return;
            }
            assign(slots, i, s);
        }
        Edit::Trigger => {
            let opts: Vec<_> = (0..KEYS.len())
                .map(|i| crate::i18n::t(label(i as u8)).to_owned())
                .collect();
            let Some(n) = popup(h, at, &opts, Some(prefs.trigger as usize)) else {
                return;
            };
            if n == 0 {
                disable(d);
                return;
            }
            prefs.trigger = n as u8;
        }
        Edit::Pick(i) => {
            if i >= 8 {
                return;
            }
            let mut choices = vec![
                tr("Clear slot", "清空此方向").to_string(),
                tr("Browse for app…", "选择程序…").to_string(),
            ];
            let mut specs = Vec::new();
            for it in &d.items {
                if let Some(s) = it.launch.as_ref().filter(|s| valid(s)) {
                    if !specs.contains(s) {
                        specs.push(s.clone());
                        choices.push(it.name.clone());
                    }
                }
            }
            for s in &d.cfg.pinned {
                if valid(s) && !specs.contains(s) {
                    specs.push(s.clone());
                    choices.push(shell::display_name(s).unwrap_or_else(|| s.clone()));
                }
            }
            let Some(j) = popup(
                h,
                at,
                &choices,
                specs.iter().position(|s| s == &slots[i]).map(|n| n + 2),
            ) else {
                return;
            };
            let target = match j {
                0 => String::new(),
                1 => {
                    let Some(s) = pick(h).filter(|s| valid(s)) else {
                        return;
                    };
                    s
                }
                _ => specs[j - 2].clone(),
            };
            assign(slots, i, target);
        }
    }
    if prefs.trigger != 0 {
        if stage::enabled()
            && message(
                h,
                tr(
                    "Turn off Stage Manager and enable Quick Switcher?",
                    "关闭台前调度并开启快捷应用轮盘？",
                ),
                MB_YESNO | MB_DEFBUTTON2,
            ) != IDYES
        {
            return;
        }
        if !install(d, &prefs) {
            conflict(h);
            return;
        }
        if stage::enabled() {
            stage::off();
        }
        d.cfg.stage_manager = false;
    }
    d.cfg.quick = prefs;
    d.persist();
}
fn pick(h: HWND) -> Option<String> {
    use windows::Win32::{
        System::Com::*,
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
        },
    };
    unsafe {
        let dlg: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dlg.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("Apps"),
            pszSpec: w!("*.exe;*.lnk"),
        }])
        .ok()?;
        dlg.Show(h).ok()?;
        let ptr = dlg
            .GetResult()
            .ok()?
            .GetDisplayName(SIGDN_FILESYSPATH)
            .ok()?;
        let s = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0.cast()));
        s
    }
}

thread_local! {
 static STATE:RefCell<Option<Wheel>>=const{RefCell::new(None)};
 static ABORT:Cell<bool>=const{Cell::new(false)};
 static ACTIVE:Cell<(isize,u32)>=const{Cell::new((0,0))};
 static SIDE:Cell<(isize,u32,bool)>=const{Cell::new((0,0,false))};
}
pub fn startup(d: &mut Dock) {
    let prefs = d.cfg.quick.clone();
    if prefs.trigger != 0 && !install(d, &prefs) {
        disable(d);
        conflict(d.hwnd);
    }
}
pub fn disable(d: &mut Dock) {
    stop();
    d.cfg.quick.trigger = 0;
    d.persist();
}
pub fn foreground(h: HWND) {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let Some(w) = state.as_mut() else { return };
        if h == w.h || h.0.is_null() {
            return;
        }
        let pid = shell::window_pid(h);
        if pid == 0 || pid == std::process::id() {
            return;
        }
        w.history.retain(|&(old, _)| old != h);
        w.history.insert(0, (h, pid));
        w.history.truncate(48);
    });
}
pub fn stop() {
    STATE.with(|s| {
        s.borrow_mut().take();
    });
}
pub fn event(h: HWND, m: u32, w: usize) {
    STATE.with(|s| {
        if let Some(wheel) = s.borrow_mut().as_mut().filter(|a| a.h == h) {
            wheel.event(m, w)
        }
    });
}
fn install(d: &mut Dock, p: &Prefs) -> bool {
    let mut pins = Vec::new();
    let mut indices = [None; 8];
    let mut prefs = p.clone();
    let mut icons = SlotIcons::default();
    for (i, s) in prefs.seed(&d.cfg.pinned).iter().enumerate() {
        if valid(s) {
            indices[i] = Some(pins.len());
            pins.push(icons.item(d, s));
        }
    }
    STATE.with(|st| {
        let mut old = st.borrow_mut();
        if let Some(w) = old.as_mut().filter(|w| w.trigger == p.trigger) {
            w.hide();
            w.tap = p.tap;
            w.pins = pins;
            w.indices = indices;
            return true;
        }
        let Some(mut wheel) = Wheel::new(p.trigger, pins, indices) else {
            return false;
        };
        wheel.tap = p.tap;
        *old = Some(wheel);
        true
    })
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_HOTKEY | WM_TIMER | BEGIN | END | SCROLL | TAP | RAW_END | PICK | CANCEL
        | WM_DISPLAYCHANGE | WM_CANCELMODE | WM_POWERBROADCAST => {
            crate::push(crate::Ev::Quick(h, m, w.0));
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(h, m, w, l),
    }
}
unsafe extern "system" fn keyboard(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if c >= 0 {
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        let (h, vk) = ACTIVE.get();
        if h != 0 {
            let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let esc = k.vkCode == VK_ESCAPE.0 as u32;
            if esc || (down && k.vkCode == VK_TAB.0 as u32) || (!down && k.vkCode == vk) {
                if esc || down {
                    ABORT.set(true);
                }
                let _ = PostMessageW(
                    HWND(h as _),
                    if esc || down { CANCEL } else { END },
                    WPARAM(0),
                    LPARAM(0),
                );
                if esc {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), c, w, l)
}
// Run the side-button hook on an otherwise idle message thread. Never consume
// a button-up without having claimed its down, or any injected input.
unsafe extern "system" fn mouse(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if c >= 0 {
        let (h, button, held) = SIDE.get();
        let m = w.0 as u32;
        let eat = EAT_BTN.get();
        if eat != 0 {
            let e = &*(l.0 as *const MSLLHOOKSTRUCT);
            if e.flags & LLMHF_INJECTED == 0 {
                let bit = match m {
                    WM_LBUTTONUP => 1,
                    WM_RBUTTONUP => 2,
                    WM_MBUTTONUP => 4,
                    WM_XBUTTONUP if e.mouseData >> 16 == button => 8,
                    _ => 0,
                };
                if bit != 0 && eat & bit != 0 {
                    EAT_BTN.set(eat & !bit);
                    return LRESULT(1);
                }
            }
        }
        let pinned = !held && PINNED.load(Ordering::Acquire) == h && h != 0;
        if pinned {
            let e = &*(l.0 as *const MSLLHOOKSTRUCT);
            if e.flags & LLMHF_INJECTED == 0 {
                let post =
                    |msg| PostMessageW(HWND(h as _), msg, WPARAM(pack(e.pt)), LPARAM(0)).is_ok();
                if m == WM_MOUSEWHEEL && SCROLL_OWNER.load(Ordering::Relaxed) == h {
                    let delta = (e.mouseData >> 16) as i16;
                    if PostMessageW(HWND(h as _), SCROLL, WPARAM(delta as usize), LPARAM(0)).is_ok()
                    {
                        return LRESULT(1);
                    }
                }
                match m {
                    WM_LBUTTONDOWN => {
                        if post(PICK) {
                            EAT_BTN.set(eat | 1);
                            return LRESULT(1);
                        }
                    }
                    WM_RBUTTONDOWN => {
                        if post(CANCEL) {
                            EAT_BTN.set(eat | 2);
                            return LRESULT(1);
                        }
                    }
                    WM_MBUTTONDOWN => {
                        if post(CANCEL) {
                            EAT_BTN.set(eat | 4);
                            return LRESULT(1);
                        }
                    }
                    WM_XBUTTONDOWN if e.mouseData >> 16 == button => {
                        if post(CANCEL) {
                            EAT_BTN.set(eat | 8);
                            return LRESULT(1);
                        }
                    }
                    _ => {}
                }
            }
        }
        if held || m == WM_XBUTTONDOWN {
            let e = &*(l.0 as *const MSLLHOOKSTRUCT);
            if e.flags & LLMHF_INJECTED == 0 {
                let (origin, start, still) = PRESS.get();
                if held
                    && still
                    && (!near(origin, e.pt)
                        || matches!(m, WM_MOUSEWHEEL | WM_LBUTTONDOWN | WM_RBUTTONDOWN))
                {
                    PRESS.set((origin, start, false));
                }
                let post =
                    |msg| PostMessageW(HWND(h as _), msg, WPARAM(pack(e.pt)), LPARAM(0)).is_ok();
                if held && m == WM_MOUSEWHEEL && SCROLL_OWNER.load(Ordering::Relaxed) == h {
                    let delta = (e.mouseData >> 16) as i16;
                    if PostMessageW(HWND(h as _), SCROLL, WPARAM(delta as usize), LPARAM(0)).is_ok()
                    {
                        return LRESULT(1);
                    }
                }
                if held && matches!(m, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
                    post(CANCEL);
                }
                if e.mouseData >> 16 == button {
                    if m == WM_XBUTTONDOWN && !held {
                        PRESS.set((e.pt, e.time, true));
                        HELD.store(h, Ordering::Release);
                        if post(BEGIN) {
                            SIDE.set((h, button, true));
                            return LRESULT(1);
                        }
                        HELD.store(0, Ordering::Release);
                    } else if m == WM_XBUTTONUP && held {
                        let raw = HELD.swap(0, Ordering::AcqRel) == h;
                        let tap = is_tap(still, origin, e.pt, start, e.time);
                        SIDE.set((h, button, false));
                        post(if tap {
                            TAP
                        } else if raw {
                            RAW_END
                        } else {
                            END
                        });
                        return LRESULT(1);
                    }
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), c, w, l)
}
fn watch_side(h: HWND, button: u32) -> Option<u32> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let dest = h.0 as isize;
    std::thread::Builder::new()
        .name("quick-side".into())
        .spawn(move || unsafe {
            SIDE.set((dest, button, false));
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let Ok(hook) = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(mouse),
                GetModuleHandleW(None).unwrap_or_default(),
                0,
            ) else {
                return;
            };
            if tx
                .send(windows::Win32::System::Threading::GetCurrentThreadId())
                .is_ok()
            {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
            }
            let _ = UnhookWindowsHookEx(hook);
        })
        .ok()?;
    rx.recv_timeout(std::time::Duration::from_secs(1)).ok()
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    x: i32,
    y: i32,
    size: u32,
    s: f32,
}
impl Layout {
    fn fit(p: POINT, r: RECT, dpi: u32) -> Option<Self> {
        let n = ((308. * dpi.max(72) as f32 / 96.).round() as i32)
            .min(r.right - r.left)
            .min(r.bottom - r.top);
        if n < 96 {
            return None;
        }
        Some(Self {
            x: (p.x - n / 2).clamp(r.left, r.right - n),
            y: (p.y - n / 2).clamp(r.top, r.bottom - n),
            size: n as u32,
            s: n as f32 / 308.,
        })
    }
    fn at(p: POINT) -> Option<Self> {
        unsafe {
            let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                return None;
            }
            let (mut dpi, mut y) = (96, 96);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
            Self::fit(p, mi.rcMonitor, dpi)
        }
    }
    fn center(self) -> POINT {
        POINT {
            x: self.x + self.size as i32 / 2,
            y: self.y + self.size as i32 / 2,
        }
    }
}
fn direction(dx: f32, dy: f32, last: Option<usize>) -> Option<usize> {
    if dx.hypot(dy) < if last.is_some() { 19. } else { 26. } {
        return None;
    }
    let a = dx.atan2(-dy);
    if let Some(i) = last {
        let diff = (a - i as f32 * FRAC_PI_4 + TAU / 2.).rem_euclid(TAU) - TAU / 2.;
        if diff.abs() < FRAC_PI_4 * 0.5 + (4.2 / dx.hypot(dy)).clamp(0.055, 0.11) {
            return last;
        }
    }
    Some(((a / FRAC_PI_4).round() as i32).rem_euclid(8) as usize)
}
fn cursor() -> Option<POINT> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p).ok()? };
    Some(p)
}
fn down(k: u32) -> bool {
    unsafe { GetAsyncKeyState(k as i32) < 0 }
}
type Target = (HWND, u32);
type Lists = [Vec<Target>; 8];
#[derive(Default)]
struct Browse {
    windows: Lists,
    index: usize,
    remainder: i32,
    changed: Option<Instant>,
    preview: Option<Preview>,
    detail: Option<Pixmap>,
    attempted: bool,
    moved: bool,
    light: (f32, f32),
    shown: bool,
    scroll_hook: Option<HHOOK>,
    opened: f32,
    checked: Option<Instant>,
}
struct Preview(isize);
impl Drop for Preview {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail(self.0);
        }
    }
}
impl Preview {
    fn show(host: HWND, target: Target, pos: Layout) -> Option<Self> {
        use windows::Win32::Graphics::Dwm::*;
        if !valid_window(target.0, target.1) {
            return None;
        }
        unsafe {
            let t = Self(DwmRegisterThumbnail(host, target.0).ok()?);
            let size = DwmQueryThumbnailSourceSize(t.0).ok()?;
            if size.cx <= 0 || size.cy <= 0 {
                return None;
            }
            let scale = pos.s * (84. / size.cx as f32).min(46. / size.cy as f32);
            let (x, y) = (
                (size.cx as f32 * scale / 2.).round() as i32,
                (size.cy as f32 * scale / 2.).round() as i32,
            );
            let c = pos.size as i32 / 2;
            DwmUpdateThumbnailProperties(
                t.0,
                &DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: 1 | 4 | 8,
                    rcDestination: RECT {
                        left: c - x,
                        top: c - y,
                        right: c + x,
                        bottom: c + y,
                    },
                    opacity: 255,
                    fVisible: true.into(),
                    ..Default::default()
                },
            )
            .ok()?;
            Some(t)
        }
    }
}
fn step(index: usize, rem: &mut i32, delta: i16, count: usize) -> usize {
    if count < 2 {
        return 0;
    }
    *rem += delta as i32;
    let steps = *rem / 120;
    *rem %= 120;
    (index as i32 - steps).rem_euclid(count as i32) as usize
}
struct Gesture {
    browse: Browse,
    pos: Layout,
    origin: POINT,
    source: HWND,
    start: Instant,
    fade: Option<Instant>,
    pinned: bool,
    selected: Option<usize>,
    last: Instant,
    weights: [f32; 8],
    glass: Option<Pixmap>,
    surface: gfx::Surface,
    labels: [Option<Pixmap>; 8],
    running: [bool; 8],
    targets: [Option<(HWND, u32)>; 8],
    hook: HHOOK,
}
struct Wheel {
    h: HWND,
    trigger: u8,
    side: Option<u32>,
    tap: bool,
    pins: Vec<Item>,
    indices: [Option<usize>; 8],
    history: Vec<(HWND, u32)>,
    groups: groups::Groups,
    shell: shell::Shell,
    gesture: Option<Gesture>,
}
impl Drop for Wheel {
    fn drop(&mut self) {
        self.hide();
        unsafe {
            if let Some(t) = self.side {
                let _ = PostThreadMessageW(t, WM_QUIT, WPARAM(0), LPARAM(0));
            } else {
                let _ = UnregisterHotKey(self.h, HOT);
            }
            let _ = DestroyWindow(self.h);
        }
    }
}
impl Wheel {
    fn new(trigger: u8, pins: Vec<Item>, indices: [Option<usize>; 8]) -> Option<Self> {
        unsafe {
            let inst = GetModuleHandleW(None).ok()?;
            let class = w!("MacDockQuickRing");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                lpszClassName: class,
                hInstance: inst.into(),
                ..Default::default()
            });
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class,
                w!("Quick Switcher"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                inst,
                None,
            )
            .ok()?;
            let (mods, key) = binding(trigger);
            let side = if trigger >= 5 {
                watch_side(h, (trigger - 4) as u32)
            } else {
                None
            };
            if (trigger >= 5 && side.is_none())
                || (trigger < 5 && RegisterHotKey(h, HOT, mods, key).is_err())
            {
                let _ = DestroyWindow(h);
                return None;
            }
            Some(Self {
                h,
                trigger,
                side,
                tap: false,
                pins,
                indices,
                history: Vec::new(),
                groups: Default::default(),
                shell: Default::default(),
                gesture: None,
            })
        }
    }
    fn hide(&mut self) {
        PINNED.store(0, Ordering::Release);
        if let Some(mut g) = self.gesture.take() {
            SCROLL_OWNER.store(0, Ordering::Relaxed);
            unsafe {
                g.disarm();
                let _ = KillTimer(self.h, 1);
                let _ = ShowWindow(self.h, SW_HIDE);
            }
        }
    }
    fn windows(&mut self) -> Lists {
        let wins = self.shell.app_windows();
        let roots = self.groups.resolve(&wins, &self.pins);
        let mut result: Lists = Default::default();
        for (w, r) in wins.iter().zip(&roots) {
            if let Some(j) = best_pinned_match(&self.pins, w)
                .or_else(|| r.as_ref().and_then(|v| groups::owner(&self.pins, v)))
            {
                let id = (w.hwnd, w.pid);
                if valid_window(w.hwnd, w.pid) && !result[j].contains(&id) {
                    result[j].push(id);
                }
            }
        }
        for list in &mut result {
            list.sort_by_key(|id| {
                self.history
                    .iter()
                    .position(|v| v == id)
                    .unwrap_or(usize::MAX)
            });
        }
        self.indices.map(|idx| {
            idx.map(|i| std::mem::take(&mut result[i]))
                .unwrap_or_default()
        })
    }
    fn snapshot(&mut self) -> [Option<Target>; 8] {
        self.windows().map(|list| list.first().copied())
    }
    fn begin(&mut self, origin: POINT, source: HWND) -> Option<Gesture> {
        if self.tap && self.side.is_some() && !source.0.is_null() {
            let id = (source, shell::window_pid(source));
            self.history.retain(|v| *v != id);
            self.history.insert(0, id);
            self.history.truncate(48);
        }
        let pos = Layout::at(origin)?;
        let n = pos.size;
        let surface = gfx::Surface::new(n, n)?;

        let center = pos.center();
        let hook = unsafe {
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(keyboard),
                GetModuleHandleW(None).ok()?,
                0,
            )
            .ok()?
        };
        ACTIVE.set((self.h.0 as isize, binding(self.trigger).1));
        ABORT.set(false);
        let moved = (center.x, center.y) != (origin.x, origin.y);
        if moved && self.side.is_some() {
            let _ =
                HELD.compare_exchange(self.h.0 as isize, 0, Ordering::AcqRel, Ordering::Acquire);
        }
        // Only relocate a clipped origin. Restore it on exit so every direction is reachable.
        if moved && unsafe { SetCursorPos(center.x, center.y) }.is_err() {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
            ACTIVE.set((0, 0));
            return None;
        }
        let windows = self.windows();
        let targets = std::array::from_fn(|i| windows[i].first().copied());
        let running = targets.map(|a| a.is_some());
        let scroll_hook = if self.side.is_none() {
            unsafe {
                SetWindowsHookExW(
                    WH_MOUSE_LL,
                    Some(keyboard_scroll),
                    GetModuleHandleW(None).unwrap_or_default(),
                    0,
                )
                .ok()
            }
        } else {
            None
        };
        let now = Instant::now();
        let mut g = Gesture {
            pos,
            origin,
            source,
            start: now,
            fade: None,
            pinned: false,
            selected: None,
            last: now,
            weights: [0.; 8],
            glass: None,
            browse: Browse {
                windows,
                scroll_hook,
                ..Default::default()
            },
            surface,
            labels: Default::default(),
            running,
            targets,
            hook,
        };
        if unsafe { SetTimer(self.h, 1, 15, None) } == 0 {
            g.disarm();
            return None;
        }
        Some(g)
    }
    fn event(&mut self, msg: u32, wp: usize) {
        let key = binding(self.trigger).1;
        if msg == BEGIN || (msg == WM_HOTKEY && wp == HOT as usize) {
            if self.gesture.as_ref().is_some_and(|g| g.fade.is_none())
                || stage::enabled()
                || down(VK_ESCAPE.0 as u32)
            {
                return;
            }
            self.hide();
            let Some(p) = (if msg == BEGIN {
                Some(unpack(wp))
            } else {
                cursor()
            }) else {
                return;
            };
            let fg = unsafe { GetForegroundWindow() };
            self.gesture = self.begin(p, fg);
            if let Some(g) = self.gesture.as_mut().filter(|_| msg != BEGIN) {
                g.browse.shown = true;
                g.paint(&self.pins, &self.indices, self.h, Instant::now());
                unsafe {
                    let _ = ShowWindow(self.h, SW_SHOWNOACTIVATE);
                }
            }
            return;
        }
        let Some(g) = &mut self.gesture else { return };
        let release = matches!(msg, END | RAW_END | TAP | PICK);
        if !release && !matches!(msg, WM_TIMER | SCROLL) {
            self.hide();
            return;
        }
        let now = Instant::now();
        if let Some(end) = g.fade {
            if end.elapsed().as_millis() >= 65 || !gfx_motion() {
                self.hide();
            } else {
                g.paint(&self.pins, &self.indices, self.h, now);
            }
            return;
        }
        let Some(p) = (if release && self.side.is_some() {
            Some(unpack(wp))
        } else {
            cursor()
        }) else {
            self.hide();
            return;
        };
        if ABORT.get()
            || stage::enabled()
            || g.source != unsafe { GetForegroundWindow() }
            || g.start.elapsed().as_secs() >= 15
            || now.duration_since(g.last).as_millis() > 800
            || down(VK_ESCAPE.0 as u32)
            || (!g.pinned && (down(VK_LBUTTON.0 as u32) || down(VK_RBUTTON.0 as u32)))
        {
            self.hide();
            return;
        }
        let c = if matches!(msg, RAW_END | TAP) {
            g.origin
        } else {
            g.pos.center()
        };
        let old = g.selected;
        // A queued scroll belongs to the highlighted app, not a later pointer position.
        if msg != SCROLL {
            g.selected = direction(
                (p.x - c.x) as f32 / g.pos.s,
                (p.y - c.y) as f32 / g.pos.s,
                old,
            );
        }
        // A lost release (desktop switch, timeout) must cancel, not select.
        if !release && self.side.is_none() && !down(key) && g.start.elapsed().as_millis() > 120 {
            self.hide();
            return;
        }
        let b = &mut g.browse;
        b.moved |= g.selected.is_some();
        let mut refreshed = false;
        if let Some(i) = g.selected {
            if old != g.selected
                || msg == SCROLL
                || b.checked.is_none_or(|t| t.elapsed().as_millis() > 300)
            {
                b.checked = Some(now);
                let list = &mut b.windows[i];
                let len = list.len();
                list.retain(|&(h, p)| valid_window(h, p));
                if len != list.len() {
                    b.index = list
                        .iter()
                        .position(|v| Some(*v) == g.targets[i])
                        .unwrap_or(0);
                    b.preview = None;
                    b.attempted = false;
                    b.detail = None;
                    refreshed = true;
                }
            }
        }
        let count = g.selected.map_or(0, |i| b.windows[i].len());
        if old != g.selected {
            b.index = 0;
            b.remainder = 0;
            b.changed = Some(now);
            b.preview = None;
            b.detail = None;
            b.attempted = false;
        }
        if self.side.is_some() || b.scroll_hook.is_some() {
            SCROLL_OWNER.store(
                if count > 1 && !release {
                    self.h.0 as isize
                } else {
                    0
                },
                Ordering::Relaxed,
            );
        }
        if msg == SCROLL && count > 1 {
            b.index = step(b.index, &mut b.remainder, wp as i16, count);
            b.preview = None;
            b.detail = None;
            b.attempted = false;
            b.changed = None;
        }
        if let Some(i) = g.selected {
            g.targets[i] = b.windows[i].get(b.index).copied();
        }
        if release {
            // Some wireless mice (e.g. UGREEN HID firmware) clear the side button bit on the first
            // 1 px motion report and emit WM_XBUTTONUP while the pointer is still in the center.
            // Keep the visible wheel open in click-to-pick mode so the user can move and left-click.
            if should_pin_on_release(
                msg,
                self.side.is_some(),
                g.pinned,
                g.selected,
                b.moved,
                b.shown,
                self.tap,
            ) {
                g.pinned = true;
                g.last = now;
                PINNED.store(self.h.0 as isize, Ordering::Release);
                return;
            }
            PINNED.store(0, Ordering::Release);
            let pick = g.selected.filter(|&i| self.indices[i].is_some());
            let tap = msg == TAP && self.tap && !b.moved && self.side.is_some();
            let shown = b.shown && b.opened > 0.05;
            b.preview = None;
            g.disarm();
            g.fade = Some(now);
            if tap {
                let src = g.source;
                let wins = self.shell.app_windows();
                let current = wins.iter().find(|w| w.hwnd == src);
                let other = |w: &shell::AppWindow| {
                    w.hwnd != src
                        && current.is_none_or(|cur| {
                            if let (Some(a), Some(b)) = (&cur.aumid, &w.aumid) {
                                a != b
                            } else if let (Some(a), Some(b)) = (&cur.exe, &w.exe) {
                                !a.eq_ignore_ascii_case(b)
                            } else {
                                cur.pid != w.pid
                            }
                        })
                };
                let prev = self
                    .history
                    .iter()
                    .copied()
                    .find(|&(h, p)| {
                        h != src
                            && wins.iter().any(|w| w.hwnd == h && w.pid == p && other(w))
                            && valid_window(h, p)
                    })
                    .or_else(|| {
                        wins.iter()
                            .find(|w| other(w) && valid_window(w.hwnd, w.pid))
                            .map(|w| (w.hwnd, w.pid))
                    });
                if let Some((h, _)) =
                    prev.filter(|_| !ABORT.get() && unsafe { GetForegroundWindow() } == src)
                {
                    shell::activate(h);
                }
            }
            if let Some(i) = pick {
                let was_running = g.running[i];
                let source = g.source;
                // Reuse the just-validated MRU window. Re-enumerate only for
                // a closed or previously absent target, never on pointer motion.
                let target = g.targets[i]
                    .filter(|&(h, pid)| valid_window(h, pid))
                    .or_else(|| self.snapshot()[i]);
                if ABORT.get() || unsafe { GetForegroundWindow() } != source {
                    return;
                }
                if let Some((h, pid)) = target {
                    if valid_window(h, pid) {
                        shell::activate(h);
                    }
                } else if !was_running {
                    if let Some(spec) = self.indices[i].and_then(|j| self.pins[j].launch.as_deref())
                    {
                        shell::launch(spec);
                    }
                }
            }
            if !shown {
                self.hide();
            }
            return;
        }
        if !b.shown && g.start.elapsed().as_millis() < 48 && g.selected.is_none() {
            g.last = now;
            return;
        }
        let first = !b.shown;
        let mut dirty = first || msg == SCROLL || refreshed;
        if !first && !b.attempted && b.changed.is_none_or(|t| t.elapsed().as_millis() >= 145) {
            b.attempted = true;
            b.preview = g
                .selected
                .and_then(|i| g.targets[i])
                .and_then(|id| Preview::show(self.h, id, g.pos));
            dirty = true;
        }
        let dx = (p.x - c.x) as f32;
        let dy = (p.y - c.y) as f32;
        let len = dx.hypot(dy).max(26. * g.pos.s);
        let aim = if g.selected.is_some() {
            (dx / len, dy / len)
        } else {
            (0., 0.)
        };
        let a = if gfx_motion() {
            1. - (-g.last.elapsed().as_secs_f32() * 32.).exp()
        } else {
            1.
        };
        if (aim.0 - b.light.0).hypot(aim.1 - b.light.1) > 0.009 {
            b.light.0 += (aim.0 - b.light.0) * a;
            b.light.1 += (aim.1 - b.light.1) * a;
            dirty = true;
        }
        if first {
            b.shown = true;
            g.start = now;
        }
        if dirty
            || old != g.selected
            || g.start.elapsed().as_millis() < 150
            || g.weights
                .iter()
                .enumerate()
                .any(|(i, &w)| (w - if Some(i) == g.selected { 1. } else { 0. }).abs() > 0.005)
        {
            g.paint(&self.pins, &self.indices, self.h, now);
            if first {
                unsafe {
                    let _ = ShowWindow(self.h, SW_SHOWNOACTIVATE);
                }
            }
        } else {
            g.last = now;
        }
    }
}
fn valid_window(h: HWND, pid: u32) -> bool {
    pid != 0
        && unsafe { IsWindow(h).as_bool() && IsWindowVisible(h).as_bool() }
        && shell::window_pid(h) == pid
}
fn gfx_motion() -> bool {
    crate::flyout::motion()
}
impl Gesture {
    fn disarm(&mut self) {
        if self.hook.0.is_null() {
            return;
        }
        let c = self.pos.center();
        unsafe {
            if let Some(hook) = self.browse.scroll_hook.take() {
                let _ = UnhookWindowsHookEx(hook);
            }
            let _ = UnhookWindowsHookEx(self.hook);
            self.hook = HHOOK::default();
            ACTIVE.set((0, 0));
            if (c.x, c.y) != (self.origin.x, self.origin.y) {
                let _ = SetCursorPos(self.origin.x, self.origin.y);
            }
        }
    }
}

fn disc(pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, r: f32, rgba: [u8; 4]) {
    if let Some(path) = PathBuilder::from_circle(x, y, r) {
        let mut paint = Paint::default();
        // Surface holds BGRA pixels for UpdateLayeredWindow.
        paint.set_color_rgba8(rgba[2], rgba[1], rgba[0], rgba[3]);
        pm.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}
fn action_label(count: usize, index: usize, closed: bool) -> String {
    match count {
        0 if closed => tr("Window closed", "窗口已关闭").into(),
        0 => tr("Launch app", "启动应用").into(),
        1 => tr("Switch window", "切换窗口").into(),
        _ => format!(
            "{} / {} {}",
            index.min(count - 1) + 1,
            count,
            tr("windows", "个窗口")
        ),
    }
}
fn backdrop(pos: Layout, capture: bool) -> Option<Pixmap> {
    let n = pos.size;
    let c = n as f32 / 2.;
    let r = 140. * pos.s;
    let edge = c - r;
    let mut pm = Pixmap::new(n, n)?;
    let mut under = if let Some(mut p) = capture
        .then(|| gfx::capture_screen(pos.x, pos.y, n, n))
        .flatten()
    {
        gfx::blur(&mut p, 22. * pos.s);
        p
    } else {
        Pixmap::new(n, n)?
    };
    if !capture {
        under.fill(tiny_skia::Color::from_rgba8(90, 58, 42, 255));
    }
    let (pane, x, y) = gfx::panel_glass(&under, edge, edge, r * 2., r * 2., r, 10. * pos.s)?;
    pm.draw_pixmap(
        x,
        y,
        pane.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    disc(&mut pm.as_mut(), c, c, r, [16, 23, 42, 110]);
    gfx::panel_sheen(&mut pm.as_mut(), edge, edge, r * 2., r * 2., r);
    gfx::plate_edge(
        &mut pm.as_mut(),
        Transform::identity(),
        (edge, edge, r * 2., r * 2.),
        r,
        1.,
        0.24,
    );
    disc(&mut pm.as_mut(), c, c, 62. * pos.s, [255, 255, 255, 23]);
    disc(&mut pm.as_mut(), c, c, 61. * pos.s, [12, 18, 35, 182]);
    Some(pm)
}
fn image(pm: &mut tiny_skia::PixmapMut, p: &Pixmap, x: f32, y: f32, k: f32, opacity: f32) {
    pm.draw_pixmap(
        0,
        0,
        p.as_ref(),
        &PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            opacity,
            ..Default::default()
        },
        Transform::from_row(
            k,
            0.,
            0.,
            k,
            x - p.width() as f32 * k * 0.5,
            y - p.height() as f32 * k * 0.5,
        ),
        None,
    )
}
impl Gesture {
    fn paint(&mut self, pins: &[Item], slots: &[Option<usize>; 8], h: HWND, now: Instant) {
        let s = self.pos.s;
        let c = self.pos.size as f32 / 2.;
        let dt = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        let t = if !gfx_motion() {
            1.
        } else if let Some(end) = self.fade {
            self.browse.opened * (1. - now.duration_since(end).as_secs_f32() / 0.065).clamp(0., 1.)
        } else {
            1. - (1. - now.duration_since(self.start).as_secs_f32() / 0.105)
                .clamp(0., 1.)
                .powi(3)
        };
        if self.fade.is_none() {
            self.browse.opened = t;
        }
        let mut pm = self.surface.pixmap();
        if self.glass.is_none() {
            self.glass = backdrop(self.pos, true);
        }
        let Some(glass) = &self.glass else { return };
        pm.data_mut().copy_from_slice(glass.data());
        let light = self.browse.light;
        let strength = light.0.hypot(light.1).min(1.);
        if strength > 0.02 {
            use tiny_skia::{Color, GradientStop, Point, RadialGradient, SpreadMode};
            let x = c + light.0 / strength * 101. * s;
            let y = c + light.1 / strength * 101. * s;
            let at = Point::from_xy(x, y);
            if let (Some(path), Some(shader)) = (
                PathBuilder::from_circle(c, c, 139. * s),
                RadialGradient::new(
                    at,
                    at,
                    67. * s,
                    vec![
                        GradientStop::new(
                            0.,
                            Color::from_rgba8(240, 250, 255, (92. * strength) as u8),
                        ),
                        GradientStop::new(
                            0.38,
                            Color::from_rgba8(218, 239, 255, (67. * strength) as u8),
                        ),
                        GradientStop::new(
                            0.70,
                            Color::from_rgba8(167, 213, 255, (19. * strength) as u8),
                        ),
                        GradientStop::new(1., Color::from_rgba8(150, 200, 255, 0)),
                    ],
                    SpreadMode::Pad,
                    Transform::identity(),
                ),
            ) {
                let mut paint = Paint::default();
                paint.shader = shader;
                pm.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        let amt = if gfx_motion() {
            1. - (-dt * 34.).exp()
        } else {
            1.
        };
        for (i, k) in self.weights.iter_mut().enumerate() {
            *k += ((if self.selected == Some(i) { 1. } else { 0. }) - *k) * amt;
        }
        for (i, slot) in slots.iter().enumerate() {
            let selected = self.selected == Some(i);
            let k = self.weights[i];
            let shift = (self.weights[(i + 7) % 8] - self.weights[(i + 1) % 8]) * 0.058;
            let (sin, cos) = (i as f32 * FRAC_PI_4 + shift).sin_cos();
            let radius = (20. + (81. + 6. * k) * t) * s;
            let (x, y) = (c + radius * sin, c - radius * cos);
            let Some(j) = slot else {
                for (w, h) in [(5., 1.), (1., 5.)] {
                    if let Some(rect) =
                        tiny_skia::Rect::from_xywh(x - w * s, y - h * s, 2. * w * s, 2. * h * s)
                    {
                        let mut pen = Paint::default();
                        pen.set_color_rgba8(255, 255, 255, (95. + 100. * k) as u8);
                        pm.fill_rect(rect, &pen, Transform::identity(), None);
                    }
                }
                continue;
            };
            let it = &pins[*j];
            if k > 0.01 {
                disc(&mut pm, x, y, 31. * s, [235, 249, 255, (32. * k) as u8]);
                disc(&mut pm, x, y, 30.3 * s, [22, 32, 55, (46. * k) as u8]);
            }
            if let Some(icon) = &it.icon {
                let scale = (40. + 12. * k) * s * (0.52 + t * 0.48)
                    / icon.width().max(icon.height()) as f32;
                image(
                    &mut pm,
                    icon,
                    x,
                    y,
                    scale,
                    if !self.browse.windows[i].is_empty() || selected {
                        1.
                    } else {
                        0.68
                    },
                );
            } else {
                disc(&mut pm, x, y, 15. * s, [140, 162, 195, 180]);
            }
            if !self.browse.windows[i].is_empty() {
                disc(
                    &mut pm,
                    x,
                    y + (25. + 5. * k) * s,
                    2.1 * s,
                    [255, 255, 255, 244],
                );
            }
            if selected {
                let font = gfx::Font {
                    face: gfx::ui_face(),
                    px: (14. * s).round() as i32,
                    weight: 600,
                };
                if self.labels[i].is_none() {
                    let mut font = font;
                    while font.px > (10. * s) as i32
                        && gfx::smooth_text_width(&it.name, font) > 108. * s as f64
                    {
                        font.px -= 1;
                    }
                    let (label, _) = crate::switcher::fit_name(&it.name, font, 146. * s);
                    self.labels[i] = gfx::smooth_text(&label, font);
                }
                let b = &mut self.browse;
                let has = b.preview.is_some();
                if let Some(text) = &self.labels[i] {
                    image(
                        &mut pm,
                        text,
                        c,
                        c - if has { 35. } else { 9. } * s,
                        ((if has { 82. } else { 104. }) * s / text.width() as f32).min(1.),
                        1.,
                    );
                }
                if b.detail.is_none() {
                    let count = b.windows[i].len();
                    let status = action_label(count, b.index, self.running[i]);
                    b.detail = gfx::smooth_text(
                        &status,
                        gfx::Font {
                            face: gfx::ui_face(),
                            px: (11. * s).round() as i32,
                            weight: 500,
                        },
                    );
                }
                if let Some(text) = &b.detail {
                    image(
                        &mut pm,
                        text,
                        c,
                        c + if has { 35. } else { 12. } * s,
                        ((if has { 82. } else { 104. }) * s / text.width() as f32).min(1.),
                        0.9,
                    );
                }
            }
        }
        if self.selected.and_then(|i| slots[i]).is_none() {
            let b = &mut self.browse;
            if b.detail.is_none() {
                b.detail = gfx::smooth_text(
                    tr("Cancel", "取消操作"),
                    gfx::Font {
                        face: gfx::ui_face(),
                        px: (13. * s).round() as i32,
                        weight: 500,
                    },
                );
            }
            if let Some(text) = &b.detail {
                image(&mut pm, text, c, c, 1., 0.90);
            }
        }
        self.surface
            .present_alpha(h, self.pos.x, self.pos.y, (255. * t) as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wheel_action_labels() {
        assert_eq!(action_label(0, 0, false), tr("Launch app", "启动应用"));
        assert_eq!(action_label(1, 0, true), tr("Switch window", "切换窗口"));
        assert!(action_label(3, 1, true).starts_with("2 / 3 "));
        assert!(action_label(2, 4, true).starts_with("2 / 2 "));
        assert_eq!(action_label(0, 0, true), tr("Window closed", "窗口已关闭"));
    }
    #[test]
    fn center_release_pins_visible_wheel_for_click_to_pick() {
        // Side-button firmware emitting WM_XBUTTONUP on first 1px move while wheel is visible:
        assert!(should_pin_on_release(RAW_END, true, false, None, false, true, false));
        assert!(should_pin_on_release(END, true, false, None, false, true, true));
        assert!(should_pin_on_release(TAP, true, false, None, false, true, false));
        // Tap-previous-app enabled + fast tap must still switch instead of pinning:
        assert!(!should_pin_on_release(TAP, true, false, None, false, true, true));
        // Dragging out to a slot and returning to center must still cancel:
        assert!(!should_pin_on_release(RAW_END, true, false, None, true, true, false));
        // Releasing on a selected slot must activate immediately:
        assert!(!should_pin_on_release(RAW_END, true, false, Some(2), true, true, false));
        // Clicking in click-to-pick mode (PICK) must finish rather than re-pin:
        assert!(!should_pin_on_release(PICK, true, true, None, false, true, false));
        // Wheel not yet shown (fast tap) or keyboard trigger must not pin:
        assert!(!should_pin_on_release(TAP, true, false, None, false, false, false));
        assert!(!should_pin_on_release(END, false, false, None, false, true, false));
    }
    #[test]
    fn fast_release_coordinates_and_taps() {
        let p = POINT {
            x: -75000,
            y: 81000,
        };
        let q = unpack(pack(p));
        assert_eq!((p.x, p.y), (q.x, q.y));
        assert!(is_tap(true, p, p, u32::MAX - 20, 40));
        assert!(!is_tap(false, p, p, 20, 65));
        assert!(!is_tap(true, p, p, 0, 166));
        for i in 0..8 {
            let a = i as f32 * FRAC_PI_4;
            let end = unpack(pack(POINT {
                x: p.x + (80. * a.sin()) as i32,
                y: p.y - (80. * a.cos()) as i32,
            }));
            assert!(!is_tap(true, p, end, 1, 30));
            assert_eq!(
                direction((end.x - p.x) as f32, (end.y - p.y) as f32, None),
                Some(i)
            );
            assert_eq!(direction(0., 0., Some(i)), None);
        }
        let mut prefs = Prefs::read(json!({"trigger":5}));
        assert!(!prefs.tap);
        prefs.tap = true;
        assert!(Prefs::read(prefs.json()).tap);
    }
    #[test]
    fn high_resolution_scroll() {
        let mut rem = 0;
        for _ in 0..3 {
            assert_eq!(step(0, &mut rem, 30, 3), 0);
        }
        assert_eq!(step(0, &mut rem, 30, 3), 2);
        assert_eq!(step(2, &mut rem, -120, 3), 0);
        assert_eq!(step(0, &mut rem, -240, 3), 2);
        assert_eq!(step(1, &mut rem, 120, 0), 0);
    }
    #[test]
    fn angular_and_radial_hysteresis() {
        for i in 0..8 {
            let a = i as f32 * FRAC_PI_4;
            let (x, y) = a.sin_cos();
            assert_eq!(direction(x * 60., -y * 60., None), Some(i));
            assert_eq!(direction(x * 22., -y * 22., None), None);
            assert_eq!(direction(x * 22., -y * 22., Some(i)), Some(i));
            assert_eq!(direction(x * 15., -y * 15., Some(i)), None);
            for delta in [0.39, 0.40, 0.42] {
                let (x, y) = (a + delta).sin_cos();
                assert_eq!(direction(x * 70., -y * 70., Some(i)), Some(i));
            }
            let (x, y) = (a + 0.51).sin_cos();
            assert_eq!(direction(x * 70., -y * 70., Some(i)), Some((i + 1) % 8));
        }
    }
    #[test]
    fn negative_monitors_edges_and_dpi() {
        for (left, top, width, height) in [
            (-1920, -640, 1920, 1080),
            (0, 0, 2560, 1440),
            (2560, -900, 1080, 1920),
            (-240, 0, 240, 320),
        ] {
            let r = RECT {
                left,
                top,
                right: left + width,
                bottom: top + height,
            };
            for dpi in [96, 120, 144, 192, 288] {
                for x in [left, left + width / 2, r.right - 1] {
                    for y in [top, top + height / 2, r.bottom - 1] {
                        let pos = Layout::fit(POINT { x, y }, r, dpi).unwrap();
                        assert!(
                            pos.x >= left
                                && pos.y >= top
                                && pos.x + pos.size as i32 <= r.right
                                && pos.y + pos.size as i32 <= r.bottom
                        );
                        assert_eq!(direction(0., -40., None), Some(0));
                    }
                }
            }
        }
    }
    #[test]
    fn fixed_pins_swap_and_clear() {
        let mut p = Prefs::default();
        assert_eq!(p.trigger, 0);
        let list = [
            r"C:\a.exe".into(),
            r"C:\b.exe".into(),
            "macdock:apps".into(),
        ];
        p.seed(&list);
        assign(p.seed(&[]), 1, list[0].clone());
        assert_eq!(p.seed(&[])[0], list[1]);
        assign(p.seed(&[]), 0, String::new());
        assert!(p.seed(&list)[0].is_empty());
        assert_eq!(p.seed(&list)[1], list[0]);
        assert_eq!(Prefs::read(p.json()), p);
        let invalid = Prefs::read(json!({"trigger":256,"apps":["http://bad.exe","file.bat"]}));
        assert_eq!(invalid.trigger, 0);
        assert!(invalid.slots.unwrap().iter().all(String::is_empty));
    }
    #[test]
    #[ignore = "native minimize/restore of a disposable owned test window"]
    fn quick_window_cycle() {
        unsafe {
            let original = GetForegroundWindow();
            let inst = GetModuleHandleW(None).unwrap();
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Quick Switcher test"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                inst,
                None,
            )
            .unwrap();
            let _ = ShowWindow(h, SW_SHOWMINNOACTIVE);
            assert!(IsIconic(h).as_bool());
            // Exercise fast release without showing a ring, moving the pointer,
            // or launching a real app. Use a single deliberately mapped test slot.
            let mut wheel = Wheel::new(1, vec![], [None; 8]).unwrap();
            let rect = crate::display::Display::primary().rect;
            let origin = POINT {
                x: (rect.left + rect.right) / 2,
                y: (rect.top + rect.bottom) / 2,
            };
            let east = POINT {
                x: origin.x + 150,
                y: origin.y,
            };
            wheel.side = Some(0);
            let start = Instant::now();
            for msg in [CANCEL, TAP, RAW_END] {
                wheel.event(BEGIN, pack(origin));
                let g = wheel.gesture.as_mut().unwrap();
                assert!(g.glass.is_none());
                g.browse.windows[2] = vec![(h, std::process::id())];
                g.running[2] = true;
                wheel.indices[2] = Some(0);
                if msg == CANCEL {
                    wheel.event(CANCEL, 0);
                    wheel.event(RAW_END, pack(east));
                } else {
                    wheel.event(msg, pack(if msg == TAP { origin } else { east }));
                }
                wheel.indices[2] = None;
                assert!(wheel.gesture.is_none());
                if msg != RAW_END {
                    assert!(IsIconic(h).as_bool());
                }
            }
            println!(
                "3 fast gestures ms={:.2}",
                start.elapsed().as_secs_f64() * 1000.
            );
            // Keep the multi-window scroll path independent of physical cursor input.
            let second = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Wheel second"),
                WS_POPUP,
                0,
                0,
                160,
                90,
                None,
                None,
                inst,
                None,
            )
            .unwrap();
            let _ = ShowWindow(second, SW_SHOWMINNOACTIVE);
            wheel.event(BEGIN, pack(origin));
            let g = wheel.gesture.as_mut().unwrap();
            let pid = std::process::id();
            g.selected = Some(2);
            g.browse.windows[2] = vec![(h, pid), (second, pid)];
            g.browse.shown = true;
            wheel.event(SCROLL, (-120i16) as usize);
            let g = wheel.gesture.as_ref().unwrap();
            assert_eq!(g.targets[2], Some((second, pid)));
            assert!(g.browse.preview.is_some());
            DestroyWindow(second).unwrap();
            wheel.event(SCROLL, 120);
            assert_eq!(wheel.gesture.as_ref().unwrap().targets[2], Some((h, pid)));
            wheel.event(CANCEL, 0);
            assert_eq!(SCROLL_OWNER.load(Ordering::Relaxed), 0);
            wheel.side = None;
            drop(wheel);
            let mut m = MSG::default();
            for _ in 0..25 {
                while PeekMessageW(&mut m, h, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                if !IsIconic(h).as_bool() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            let restored = valid_window(h, std::process::id()) && !IsIconic(h).as_bool();
            let overlay = Wheel::new(1, vec![], [None; 8]).unwrap();
            let pos = Layout::at(POINT { x: 500, y: 500 }).unwrap();
            for _ in 0..20 {
                let thumb =
                    Preview::show(overlay.h, (h, std::process::id()), pos).expect("DWM preview");
                let id = thumb.0;
                drop(thumb);
                assert!(windows::Win32::Graphics::Dwm::DwmQueryThumbnailSourceSize(id).is_err());
            }
            if GetForegroundWindow() == h {
                let _ = SetForegroundWindow(original);
            }
            DestroyWindow(h).unwrap();
            assert!(restored);
            assert!(!valid_window(h, std::process::id()));
            assert!(Preview::show(overlay.h, (h, std::process::id()), pos).is_none());
        }
    }
    #[test]
    fn no_reserved_bindings() {
        for k in 1..5 {
            let (mods, vk) = binding(k);
            assert_ne!(vk, VK_TAB.0 as u32);
            assert_ne!(vk, VK_F3.0 as u32);
            assert!(![b'N' as u32, b'L' as u32].contains(&vk));
            if vk == 32 {
                assert_ne!(mods, MOD_ALT | MOD_NOREPEAT);
            }
        }
    }
    fn stats(label: &str) {
        #[link(name = "psapi")]
        extern "system" {
            fn GetProcessMemoryInfo(p: isize, c: *mut usize, len: u32) -> i32;
        }
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
            let mut mem = [0usize; 11];
            let size = std::mem::size_of_val(&mem) as u32;
            let p = GetCurrentProcess();
            assert_ne!(
                GetProcessMemoryInfo(p.0 as isize, mem.as_mut_ptr(), size),
                0
            );
            let (mut a, mut b, mut k, mut u) = Default::default();
            GetProcessTimes(p, &mut a, &mut b, &mut k, &mut u).unwrap();
            let cpu = |f: windows::Win32::Foundation::FILETIME| {
                ((f.dwHighDateTime as u64) << 32) + f.dwLowDateTime as u64
            };
            println!(
                "{label}: WS={:.2}MiB private={:.2}MiB cpu={:.3}ms",
                mem[2] as f64 / 1048576.,
                mem[9] as f64 / 1048576.,
                (cpu(k) + cpu(u)) as f64 / 10000.
            );
        }
    }
    #[test]
    #[ignore = "read-only native rendering and hotkey registration on an interactive Windows desktop"]
    fn quick_probe() {
        unsafe {
            use windows::Win32::System::Com::*;
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            crate::i18n::set("zh-CN");
            gfx::load_fonts();
            let mut cfg = crate::config::Config::default();
            if let Ok(s) = std::fs::read_to_string(format!(
                r"{}\MacDock-Preview-V2\config.json",
                std::env::var("APPDATA").unwrap()
            )) {
                if let Ok(v) = serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')) {
                    if let Some(a) = v["Pinned"].as_array() {
                        cfg.pinned = a
                            .iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect();
                    }
                }
            }
            let mut dock = Dock::new(HWND::default(), cfg, crate::display::Display::primary());
            let mut prefs = Prefs::default();
            prefs.trigger = 1;
            prefs.seed(&dock.cfg.pinned);
            stats("cold");
            for s in prefs
                .seed(&dock.cfg.pinned)
                .iter()
                .filter(|s| !s.is_empty())
            {
                let item = dock.pinned_item(s);
                dock.items.push(item);
            }
            stats("warm");
            let start = Instant::now();
            assert!(install(&mut dock, &prefs));
            println!(
                "prepare_ms={:.2} pid={}",
                start.elapsed().as_secs_f64() * 1000.,
                std::process::id()
            );
            assert!(Wheel::new(1, vec![], [None; 8]).is_none());
            stats("idle-start");
            std::thread::sleep(std::time::Duration::from_millis(2500));
            stats("idle-end");
            STATE.with(|st| {
                let mut st = st.borrow_mut();
                let q = st.as_mut().unwrap();
                assert!(q.gesture.is_none());
                let at = Instant::now();
                let running = q.snapshot().map(|e| e.is_some());
                println!(
                    "slots={} icons={} snapshot_ms={:.2}",
                    q.pins.len(),
                    q.pins.iter().filter(|p| p.icon.is_some()).count(),
                    at.elapsed().as_secs_f64() * 1000.
                );
                let m = crate::display::Display::primary().rect;
                let center = POINT {
                    x: (m.left + m.right) / 2,
                    y: (m.top + m.bottom) / 2,
                };
                for i in 0..6 {
                    let t = Instant::now();
                    let mut gesture = q.begin(center, GetForegroundWindow()).unwrap();
                    gesture.paint(&q.pins, &q.indices, q.h, Instant::now());
                    println!("gesture{} ms={:.2}", i, t.elapsed().as_secs_f64() * 1000.);
                    if i == 0 {
                        stats("held");
                    }
                    q.gesture = Some(gesture);
                    q.event(CANCEL, 0);
                    q.event(END, 0);
                    assert!(q.gesture.is_none());
                }
                stats("released");
                let n = 462;
                let pos = Layout {
                    x: 0,
                    y: 0,
                    size: n,
                    s: 1.5,
                };
                let now = Instant::now();
                let mut g = Gesture {
                    pos,
                    origin: pos.center(),
                    source: HWND::default(),
                    start: now,
                    fade: None,
                    pinned: false,
                    selected: None,
                    last: now,
                    weights: [0.; 8],
                    glass: backdrop(pos, false),
                    browse: Default::default(),
                    surface: gfx::Surface::new(n, n).unwrap(),
                    labels: Default::default(),
                    running,
                    targets: [None; 8],
                    hook: HHOOK::default(),
                };
                let render = Instant::now();
                for i in 0..48 {
                    g.selected = Some((i / 6) % 8);
                    let a = g.selected.unwrap() as f32 * FRAC_PI_4;
                    g.browse.light = (a.sin(), -a.cos());
                    g.browse.detail = None;
                    g.paint(
                        &q.pins,
                        &q.indices,
                        q.h,
                        now + std::time::Duration::from_millis(16 * i as u64 + 120),
                    );
                    if i == 17 {
                        assert!(gfx::save_png(
                            "target/quick-ring.png",
                            n,
                            n,
                            g.surface.bytes()
                        ));
                    }
                }
                println!("48_frames_ms={:.2}", render.elapsed().as_secs_f64() * 1000.);
                for (name, count) in [("launch", 0), ("switch", 1), ("multiple", 3), ("cancel", 0)]
                {
                    g.selected = (name != "cancel").then_some(2);
                    g.browse.light = if g.selected.is_some() {
                        (1., 0.)
                    } else {
                        (0., 0.)
                    };
                    g.browse.detail = None;
                    g.browse.windows[2] = vec![(HWND::default(), 0); count];
                    g.running[2] = count > 0;
                    g.browse.index = usize::from(count > 1);
                    g.paint(
                        &q.pins,
                        &q.indices,
                        q.h,
                        now + std::time::Duration::from_millis(
                            1000 + count as u64 * 200 + if name == "cancel" { 1000 } else { 0 },
                        ),
                    );
                    assert!(gfx::save_png(
                        &format!("target/quick-{name}.png"),
                        n,
                        n,
                        g.surface.bytes()
                    ));
                }
                q.gesture = Some(g);
                q.event(CANCEL, 0);
                q.event(END, 0);
                assert!(q.gesture.is_none());
                assert!(!IsWindowVisible(q.h).as_bool());
                assert!(!valid_window(q.h, 0));
            });
            stop();
            stats("disabled");
            let tmp = Wheel::new(1, vec![], [None; 8]).unwrap();
            let handle = tmp.h;
            drop(tmp);
            assert!(!valid_window(handle, std::process::id()));
        }
    }
}
