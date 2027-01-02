//! Red unread badges for dock icons (port of Badges.cs). Windows keeps app badges inside its taskbar (not
//! readable while it is hidden), so the count comes from two places apps do expose: a "(N) " prefix in a
//! window title (WhatsApp Web, Gmail, many chat apps) and toasts still waiting in the Action Center that
//! arrived after the app was last in front.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};

use windows::core::HSTRING;
use windows::core::{s, w};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::UI::Shell::{ApplicationActivationManager, IApplicationActivationManager};

/// 括号前缀是通用格式。无空格、方括号和中文全角形式只对聊天客户端开放，
/// 避免把普通文档名、项目编号、年份误报为消息。
pub fn from_title(title: &str, chat: bool) -> u32 {
    let title = title.trim_start();
    let prefix = if chat {
        ["微信", "腾讯QQ", "QQ", "WeChat", "Weixin"]
            .into_iter()
            .find_map(|name| title.strip_prefix(name).map(str::trim_start))
    } else {
        None
    };
    let s = prefix.unwrap_or(title);
    let (rest, end) = match s.as_bytes().first() {
        Some(b'(') => (&s[1..], ')'),
        Some(b'[') if chat => (&s[1..], ']'),
        _ if chat && s.starts_with('（') => (&s['（'.len_utf8()..], '）'),
        _ => return 0,
    };
    let len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=4).contains(&len) {
        return 0;
    }
    let after = &rest[len..];
    let Some(tail) = after.strip_prefix('+').unwrap_or(after).strip_prefix(end) else { return 0 };
    if (!chat && !tail.starts_with([' ', '\t'])) || (prefix.is_some() && !tail.trim().is_empty()) {
        return 0;
    }
    rest[..len].parse().unwrap_or(0)
}

#[test]
fn chat_titles_accept_localized_counts_without_treating_numbers_as_alerts() {
    for (s, n) in [("(12)微信", 12), ("（23）微信", 23), ("[4] QQ", 4), ("QQ(99+)", 99), ("微信 （42）", 42)]
    {
        assert_eq!(from_title(s, true), n);
        assert_eq!(from_title(s, false), 0);
    }
    assert_eq!(from_title("(99+) Inbox", false), 99);
    for s in ["(0) QQ", "(12345) 微信", "WeChat (8) backup", "（x）", "2026", "(3]"] {
        assert_eq!(from_title(s, true), 0);
    }
}

// ---------- Action Center toasts (%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db)

type Open = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type Close = unsafe extern "C" fn(*mut c_void) -> c_int;
type Busy = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type Prepare = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
type Step = unsafe extern "C" fn(*mut c_void) -> c_int;
type Finalize = unsafe extern "C" fn(*mut c_void) -> c_int;
type ColText = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
type ColI64 = unsafe extern "C" fn(*mut c_void, c_int) -> i64;
#[cfg(not(test))]
type BindText = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int, *mut c_void) -> c_int;

// winsqlite3.dll ships with Windows; loaded at run time so the build needs no import library.
static DLL: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
fn sqlite_lib() -> windows::Win32::Foundation::HMODULE {
    windows::Win32::Foundation::HMODULE(*DLL.get_or_init(|| unsafe {
        LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_or(0, |m| m.0 as isize)
    }) as _)
}
macro_rules! f {
    ($lib:expr, $name:expr, $t:ty) => {
        match GetProcAddress($lib, $name) {
            // Callers wrap the whole lookup in an unsafe block.
            Some(p) => std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(p),
            None => return Default::default(),
        }
    };
}

/// App id (AUMID) and arrival time (FILETIME UTC) of every toast in the Action Center.
/// winsqlite3.dll ships with Windows; loaded at run time so the build needs no import library.
pub(crate) fn toasts() -> Option<Vec<(String, i64)>> {
    read_rows(false).map(|rows| rows.into_iter().map(|n| (n.app, n.at)).collect())
}

fn decorate(rows: &mut [Notice]) {
    // 只在面板线程加载名称和图标。COM 失败时仍可显示来自数据库的文本。
    let com = crate::platform::com::sta();
    let mut groups = HashMap::new();
    let mut names = HashMap::new();
    let mut icons = HashMap::new();
    for n in rows {
        let next = groups.len();
        n.group = *groups.entry(n.app.clone()).or_insert(next);
        let name = names.entry(n.app.clone()).or_insert_with(|| {
            let fallback = n.app.split('!').next().unwrap_or("").rsplit(['\\', '.']).next().unwrap_or("");
            if com.is_err() || n.app.contains(['/', '\\', ':']) {
                fallback.to_owned()
            } else {
                crate::shell::friendly_name(None, Some(&n.app), fallback)
            }
        });
        if com.is_ok() && !n.app.contains(['/', '\\', ':']) && (icons.len() < 16 || icons.contains_key(&n.app)) {
            n.icon = icons
                .entry(n.app.clone())
                .or_insert_with(|| {
                    crate::shell::icon(&format!(r"shell:AppsFolder\{}", n.app), 72).map(std::sync::Arc::new)
                })
                .clone();
        }
        n.app.clone_from(name);
    }
}

// 区分一次成功的空结果与系统通知库暂时繁忙，避免一次失败把红点清空。
fn read_rows(details: bool) -> Option<Vec<Notice>> {
    let mut list = Vec::new();
    let db_path = format!(
        "{}\\Microsoft\\Windows\\Notifications\\wpndatabase.db",
        std::env::var("LOCALAPPDATA").unwrap_or_default()
    );
    if !std::path::Path::new(&db_path).exists() {
        return None;
    }
    unsafe {
        let lib = sqlite_lib();
        if lib.is_invalid() {
            return None;
        }
        let open: Open = f!(lib, s!("sqlite3_open_v2"), Open);
        let close: Close = f!(lib, s!("sqlite3_close"), Close);
        let busy: Busy = f!(lib, s!("sqlite3_busy_timeout"), Busy);
        let prepare: Prepare = f!(lib, s!("sqlite3_prepare_v2"), Prepare);
        let step: Step = f!(lib, s!("sqlite3_step"), Step);
        let finalize: Finalize = f!(lib, s!("sqlite3_finalize"), Finalize);
        let col_text: ColText = f!(lib, s!("sqlite3_column_text"), ColText);
        let col_i64: ColI64 = f!(lib, s!("sqlite3_column_int64"), ColI64);

        let Ok(path) = CString::new(db_path) else { return None };
        let mut db = std::ptr::null_mut();
        if open(path.as_ptr(), &mut db, 1 /* READONLY */, std::ptr::null()) != 0 {
            if !db.is_null() {
                close(db);
            }
            return None;
        }
        busy(db, 200);
        let fields = if details { ", substr(cast(n.Payload as text),1,16384)" } else { "" };
        let tail = if details { " order by n.ArrivalTime desc limit 60" } else { "" };
        let sql=CString::new(format!("select n.Id,h.PrimaryId,n.ArrivalTime,n.Tag,n.\"Group\"{fields} from Notification n join NotificationHandler h on h.RecordId=n.HandlerId where n.Type='toast'{tail}")).unwrap();
        let mut st = std::ptr::null_mut();
        let mut status = -1;
        if prepare(db, sql.as_ptr(), -1, &mut st, std::ptr::null_mut()) == 0 {
            loop {
                status = step(st);
                if status != 100 {
                    break;
                }
                let t = col_text(st, 1);
                if !t.is_null() {
                    let app = CStr::from_ptr(t).to_string_lossy().into_owned();
                    let tag_ptr = col_text(st, 3);
                    let tag = if tag_ptr.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(tag_ptr).to_string_lossy().into_owned()
                    };
                    let group_ptr = col_text(st, 4);
                    let toast_group = if group_ptr.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(group_ptr).to_string_lossy().into_owned()
                    };
                    let payload = if details { col_text(st, 5) } else { std::ptr::null() };
                    let lines =
                        if payload.is_null() { vec![] } else { text_nodes(&CStr::from_ptr(payload).to_string_lossy()) };
                    list.push(Notice {
                        group: 0,
                        app: app.clone(),
                        aumid: app,
                        toast_id: col_i64(st, 0),
                        at: col_i64(st, 2),
                        tag,
                        toast_group,
                        lines,
                        icon: None,
                    });
                }
            }
            finalize(st);
        }
        close(db);
        if status != 101 {
            return None;
        }
    }
    Some(list)
}

// ---------- when each app was last looked at, so toasts already seen don't keep a badge up

/// Delete every toast from the Action Center's database, as its "clear all" does.
/// Busy retries ride on the write lock the system notification service shares in WAL mode.
#[cfg(not(test))]
fn run_delete(sql: &str, bind: Option<&str>) -> bool {
    let db_path = format!(
        "{}\\Microsoft\\Windows\\Notifications\\wpndatabase.db",
        std::env::var("LOCALAPPDATA").unwrap_or_default()
    );
    if !std::path::Path::new(&db_path).exists() {
        return true;
    }
    unsafe {
        let lib = sqlite_lib();
        if lib.is_invalid() {
            return false;
        }
        let open: Open = f!(lib, s!("sqlite3_open_v2"), Open);
        let close: Close = f!(lib, s!("sqlite3_close"), Close);
        let busy: Busy = f!(lib, s!("sqlite3_busy_timeout"), Busy);
        let prepare: Prepare = f!(lib, s!("sqlite3_prepare_v2"), Prepare);
        #[cfg(not(test))]
        let bind_text: BindText = f!(lib, s!("sqlite3_bind_text"), BindText);
        let step: Step = f!(lib, s!("sqlite3_step"), Step);
        let finalize: Finalize = f!(lib, s!("sqlite3_finalize"), Finalize);

        let Ok(path) = CString::new(db_path) else { return false };
        let mut db = std::ptr::null_mut();
        if open(path.as_ptr(), &mut db, 2 /* READWRITE */, std::ptr::null()) != 0 {
            if !db.is_null() {
                close(db);
            }
            return false;
        }
        busy(db, 2000);
        let Ok(sql) = CString::new(sql) else {
            close(db);
            return false;
        };
        let value = match bind.map(CString::new) {
            Some(Ok(value)) => Some(value),
            Some(Err(_)) => {
                close(db);
                return false;
            }
            None => None,
        };
        for attempt in 0..3 {
            let mut st = std::ptr::null_mut();
            if prepare(db, sql.as_ptr(), -1, &mut st, std::ptr::null_mut()) != 0 {
                break;
            }
            if let Some(v) = &value {
                #[cfg(not(test))]
                if bind_text(st, 1, v.as_ptr(), -1, std::ptr::null_mut()) != 0 {
                    finalize(st);
                    break;
                }
            }
            match step(st) {
                101 => {
                    finalize(st);
                    close(db);
                    return true;
                }
                // SQLITE_BUSY: the service is writing this instant; retry shortly.
                5 if attempt < 2 => std::thread::sleep(std::time::Duration::from_millis(120)),
                _ => break,
            }
            finalize(st);
        }
        close(db);
        false
    }
}

struct ToastTarget {
    id: i64,
    aumid: String,
    tag: String,
    group: String,
}

#[cfg(not(test))]
fn platform_history() -> Option<windows::UI::Notifications::ToastNotificationHistory> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    windows::UI::Notifications::ToastNotificationManager::History().ok()
}

/// Ask the Windows notification platform to remove these toasts so Win+N drops
/// them as well as MacDock's own list. Untagged toasts cannot be removed one by
/// one through WinRT, so those fall back to clearing that app's whole history.
#[cfg(not(test))]
fn remove_platform_toasts(targets: &[ToastTarget]) -> (bool, Vec<String>) {
    if targets.is_empty() {
        return (true, Vec::new());
    }
    let Some(history) = platform_history() else { return (false, Vec::new()) };
    let mut ok = true;
    let mut cleared: Vec<String> = Vec::new();
    for target in targets {
        if !target.tag.is_empty() && !target.group.is_empty() {
            let removed = history.RemoveGroupedTagWithId(
                &HSTRING::from(target.tag.as_str()),
                &HSTRING::from(target.group.as_str()),
                &HSTRING::from(target.aumid.as_str()),
            );
            if removed.is_ok() {
                continue;
            }
        }
        if cleared.iter().any(|a| a.eq_ignore_ascii_case(&target.aumid)) {
            continue;
        }
        if history.ClearWithId(&HSTRING::from(target.aumid.as_str())).is_ok() {
            cleared.push(target.aumid.clone());
        } else {
            ok = false;
        }
    }
    (ok, cleared)
}

#[cfg(test)]
fn remove_platform_toasts(targets: &[ToastTarget]) -> (bool, Vec<String>) {
    for target in targets {
        let _ = (&target.aumid, &target.tag, &target.group);
    }
    (true, Vec::new())
}

#[cfg(not(test))]
fn clear_platform_app(aumid: &str) -> bool {
    let Some(history) = platform_history() else { return false };
    history.ClearWithId(&HSTRING::from(aumid)).is_ok()
}

#[cfg(not(test))]
fn delete_toasts_matching(aumid: Option<&str>) -> bool {
    let platform_ok = if let Some(aumid) = aumid {
        clear_platform_app(aumid)
    } else {
        let Some(rows) = read_rows(false) else { return false };
        let targets: Vec<ToastTarget> = rows
            .into_iter()
            .map(|n| ToastTarget { id: n.toast_id, aumid: n.aumid, tag: n.tag, group: n.toast_group })
            .collect();
        remove_platform_toasts(&targets).0
    };
    let sql = if aumid.is_some() {
        "DELETE FROM Notification WHERE Type='toast' AND HandlerId IN (SELECT RecordId FROM NotificationHandler WHERE PrimaryId=?)"
    } else {
        "DELETE FROM Notification WHERE Type='toast'"
    };
    let db_ok = run_delete(sql, aumid);
    platform_ok && db_ok
}

#[cfg(not(test))]
fn delete_toasts_by_ids(ids: &[i64]) -> bool {
    if ids.is_empty() {
        return true;
    }
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    run_delete(&format!("DELETE FROM Notification WHERE Type='toast' AND Id IN ({list})"), None)
}

#[cfg(test)]
fn delete_toasts_matching(_: Option<&str>) -> bool {
    true
}

#[cfg(test)]
fn delete_toasts_by_ids(_: &[i64]) -> bool {
    true
}

/// Resolve a notification's AUMID to a launchable target. Native desktop apps
/// appear in AppsFolder by short name (e.g. "Chrome"), while packaged apps use
/// their full AUMID; both are launched through ShellExecute on shell:AppsFolder\<id>.
fn launch_target(aumid: &str) -> Option<String> {
    if aumid.is_empty() || aumid.contains(['/', '\\', ':']) {
        return None;
    }
    let spec = format!(r"shell:AppsFolder\{aumid}");
    let target = if aumid.contains('!') {
        spec.clone()
    } else {
        crate::launcher::catalog::registered_apps()
            .into_iter()
            .find(|(_, s)| s.eq_ignore_ascii_case(&spec))
            .map(|(_, s)| s)
            .unwrap_or(spec)
    };
    Some(target)
}

fn short_aumid(aumid: &str) -> &str {
    aumid.rsplit_once('!').map_or(aumid, |(_, tail)| tail)
}

fn aumid_matches(left: &str, right: &str) -> bool {
    if left.is_empty() || right.is_empty() {
        return false;
    }
    if left.eq_ignore_ascii_case(right) {
        return true;
    }
    match (left.split_once('!'), right.split_once('!')) {
        (Some((package, _)), None) => package.eq_ignore_ascii_case(right),
        (None, Some((package, _))) => package.eq_ignore_ascii_case(left),
        _ => false,
    }
}

/// Focus an already-open window belonging to this app; returns true only if a
/// live window was actually matched and raised.
fn focus_open_app(aumid: &str, name: &str) -> bool {
    if aumid.is_empty() {
        return false;
    }
    let wins = crate::shell::Shell::default().app_windows();
    let fallback = if aumid.contains('!') { "" } else { short_aumid(aumid).rsplit(['\\', '.']).next().unwrap_or("") };
    let label = if name.is_empty() { fallback } else { name };
    let key = |w: &crate::shell::AppWindow| {
        w.window_aumid.as_deref().is_some_and(|id| aumid_matches(id, aumid))
            || w.aumid.as_deref().is_some_and(|id| aumid_matches(id, aumid))
            || (!fallback.is_empty()
                && w.exe.as_deref().is_some_and(|exe| {
                    let stem = std::path::Path::new(exe).file_stem().map(|s| s.to_string_lossy().into_owned());
                    stem.as_deref().is_some_and(|stem| {
                        stem.eq_ignore_ascii_case(fallback) || (!label.is_empty() && stem.eq_ignore_ascii_case(label))
                    })
                }))
    };
    let Some(h) = wins.iter().find(|w| key(w)).map(|w| w.hwnd) else { return false };
    crate::shell::activate(h);
    true
}

fn activate_packaged(aumid: &str) -> bool {
    if !aumid.contains('!') {
        return false;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(mgr) = CoCreateInstance::<_, IApplicationActivationManager>(
            &ApplicationActivationManager,
            None,
            CLSCTX_LOCAL_SERVER,
        ) else {
            return false;
        };
        mgr.ActivateApplication(&HSTRING::from(aumid), None, windows::Win32::UI::Shell::ACTIVATEOPTIONS::default())
            .is_ok()
    }
}

#[test]
fn notification_aumid_matching_handles_packaged_and_desktop_ids() {
    assert!(aumid_matches("QQ", "QQ"));
    assert!(aumid_matches("qq", "QQ"));
    assert!(aumid_matches("Microsoft.ScreenSketch_8wekyb3d8bbwe!App", "microsoft.screensketch_8wekyb3d8bbwe!app"));
    assert!(aumid_matches("Microsoft.ScreenSketch_8wekyb3d8bbwe", "Microsoft.ScreenSketch_8wekyb3d8bbwe!App"));
    assert!(!aumid_matches("Microsoft.ScreenSketch_8wekyb3d8bbwe!App", "Other_8wekyb3d8bbwe!App"));
    assert!(!aumid_matches("QQ", "Microsoft.ScreenSketch_8wekyb3d8bbwe!App"));
    assert!(!aumid_matches("", "QQ"));
}

/// Expanded card is 148 DIP vs 84 collapsed; plus 8 DIP gap between cards.
const ROW_H: f32 = 92.;
const ROW_OPEN_EXTRA: f32 = 64.;
const HEADER_H: f32 = 50.;
const FOOTER_H: f32 = 32.;

fn page_capacity(visible: &[(usize, usize, bool)], first: usize, expanded: Option<usize>, budget: f32) -> usize {
    let mut used = 0.;
    let mut count = 0;
    for &(i, _, _) in visible.iter().skip(first) {
        let need = ROW_H + if expanded == Some(i) { ROW_OPEN_EXTRA } else { 0. };
        if used + need > budget && count > 0 {
            break;
        }
        used += need;
        count += 1;
    }
    count
}

fn first_for_expanded(visible: &[(usize, usize, bool)], target: usize, budget: f32) -> usize {
    let Some(idx) = visible.iter().position(|row| row.0 == target) else { return 0 };
    let mut used = ROW_H + ROW_OPEN_EXTRA;
    let mut first = idx;
    while first > 0 {
        let need = ROW_H + if visible[first - 1].0 == target { ROW_OPEN_EXTRA } else { 0. };
        if used + need > budget {
            break;
        }
        used += need;
        first -= 1;
    }
    first
}

fn max_first(visible: &[(usize, usize, bool)], expanded: Option<usize>, budget: f32) -> usize {
    let target = expanded.and_then(|expanded| visible.iter().position(|row| row.0 == expanded));
    let limit = target.unwrap_or(visible.len().saturating_sub(1));
    let mut first = 0;
    while first < limit {
        let cap = page_capacity(visible, first, expanded, budget);
        if cap == 0 || first + cap >= visible.len() {
            break;
        }
        first += 1;
    }
    first
}

// Read the toast text only while the notification panel is open. No links,
// images, markup, or commands from a notification are executed or persisted.
#[derive(Default)]
struct Notice {
    group: usize,
    app: String,
    aumid: String,
    toast_id: i64,
    tag: String,
    toast_group: String,
    at: i64,
    lines: Vec<String>,
    icon: Option<std::sync::Arc<tiny_skia::Pixmap>>,
}

fn text_nodes(xml: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = xml;
    while let Some((_, part)) = rest.split_once("<text") {
        rest = part;
        if !part.starts_with([' ', '>', '\t', '\n', '\r']) {
            continue;
        }
        let Some((_, body)) = part.split_once('>') else { break };
        let Some((content, tail)) = body.split_once("</text>") else { break };
        rest = tail;
        let text = content
            .trim()
            .trim_start_matches("<![CDATA[")
            .trim_end_matches("]]>")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            out.push(text.chars().take(220).collect());
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

#[derive(Default)]
struct StackMotion {
    open: Option<usize>,
    transition: Option<(std::time::Instant, usize, bool)>,
}
pub struct Center {
    stacks: StackMotion,
    swipe: Option<(u32, f32, f32)>,
    skip_click: bool,
    rows: Vec<Notice>,
    rx: Option<std::sync::mpsc::Receiver<(bool, bool, Vec<Notice>)>>,
    refreshed: std::time::Instant,
    hwnd: isize,
    first: usize,
    expanded: Option<usize>,
    failed: bool,
    clear_failed: bool,
    work_h: f32,
    pending_clear: Option<String>,
}
impl Center {
    pub fn new() -> Self {
        Self {
            swipe: None,
            skip_click: false,
            stacks: StackMotion::default(),
            rows: vec![],
            rx: None,
            refreshed: std::time::Instant::now(),
            hwnd: 0,
            first: 0,
            expanded: None,
            failed: false,
            clear_failed: false,
            work_h: 540.,
            pending_clear: None,
        }
    }
    fn budget(&self) -> f32 {
        let half = (self.work_h * 0.5).clamp(280., 540.);
        (half - HEADER_H - FOOTER_H).max(ROW_H * 2.)
    }
    fn clamp_first(&mut self) {
        let visible = self.visible_rows();
        let max = max_first(&visible, self.expanded, self.budget());
        self.first = self.first.min(max);
    }
    // Group by the original application ID, even if friendly names collide.
    fn visible_rows(&self) -> Vec<(usize, usize, bool)> {
        let mut result = Vec::with_capacity(self.rows.len());
        for (i, n) in self.rows.iter().enumerate() {
            if self.rows[..i].iter().any(|other| other.group == n.group) {
                continue;
            }
            let rest = self.rows[i + 1..].iter().enumerate().filter(|(_, r)| r.group == n.group);
            result.push((i, 1 + rest.clone().count(), false));
            if self.stacks.open == Some(n.group) || self.stacks.transition.is_some_and(|(_, g, _)| g == n.group) {
                result.extend(rest.map(|(k, _)| (i + 1 + k, 1, true)));
            }
        }
        result
    }
    fn toggle(&mut self, i: usize) {
        let Some(n) = self.rows.get(i) else { return };
        let group = n.group;
        let opening = self.stacks.open != Some(group);
        self.stacks.open = opening.then_some(group);
        self.stacks.transition = crate::flyout::motion().then(|| (std::time::Instant::now(), group, opening));
        self.expanded = None;
        let head = self.visible_rows().iter().position(|r| r.0 == i).unwrap_or(0);
        if opening {
            self.first = head.min(max_first(&self.visible_rows(), None, self.budget()));
        } else {
            self.first = self.first.min(head);
            self.clamp_first();
        }
    }
    fn dismiss(&mut self, id: u32) {
        let i = match id {
            1000..=1999 => id - 1000,
            2000..=2999 => id - 2000,
            10..=999 => id - 10,
            _ => return,
        } as usize;
        let Some(n) = self.rows.get(i) else {
            return;
        };
        let group = n.group;
        let target = |row: &Notice| ToastTarget {
            id: row.toast_id,
            aumid: row.aumid.clone(),
            tag: row.tag.clone(),
            group: row.toast_group.clone(),
        };
        let targets: Vec<ToastTarget> = if self.stacks.open != Some(group) {
            self.rows.iter().filter(|row| row.group == group).map(target).collect()
        } else {
            vec![target(n)]
        };
        let (platform_ok, cleared_apps) = remove_platform_toasts(&targets);
        if !platform_ok {
            return;
        }
        let mut ids: Vec<i64> = targets.iter().map(|t| t.id).collect();
        for row in &self.rows {
            if cleared_apps.iter().any(|a| a.eq_ignore_ascii_case(&row.aumid)) && !ids.contains(&row.toast_id) {
                ids.push(row.toast_id);
            }
        }
        if !delete_toasts_by_ids(&ids) {
            return;
        }
        self.rows.retain(|row| !ids.contains(&row.toast_id));
        self.stacks = StackMotion::default();
        self.expanded = None;
        self.clamp_first();
    }
    fn refresh(&mut self) {
        self.load(false);
    }
    // "Clear all": drop every toast from the Action Center database, then reload.
    fn clear_all(&mut self) {
        self.rows.clear();
        self.first = 0;
        self.expanded = None;
        self.stacks = StackMotion::default();
        self.load(true);
    }
    fn load(&mut self, clear: bool) {
        if self.rx.is_some() {
            return;
        }
        let (area, _) = crate::display::cursor_work_area();
        self.work_h = (area.bottom - area.top) as f32;
        let (tx, rx) = std::sync::mpsc::channel();
        let h = self.hwnd;
        self.failed = false;
        self.clear_failed = false;
        self.refreshed = std::time::Instant::now();
        let clear_aumid = if clear { None } else { self.pending_clear.take() };
        if std::thread::Builder::new()
            .name("notification-panel".into())
            .spawn(move || {
                let ok =
                    if clear || clear_aumid.is_some() { delete_toasts_matching(clear_aumid.as_deref()) } else { true };
                let rows = if let Some(mut rows) = read_rows(true) {
                    decorate(&mut rows);
                    Some(rows)
                } else {
                    None
                };
                if tx.send((rows.is_some(), ok, rows.unwrap_or_default())).is_ok()
                    && crate::shell::window_pid(windows::Win32::Foundation::HWND(h as _)) == std::process::id()
                {
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                            windows::Win32::Foundation::HWND(h as _),
                            crate::flyout::WM_FLY_DATA,
                            windows::Win32::Foundation::WPARAM(0),
                            windows::Win32::Foundation::LPARAM(0),
                        );
                    }
                }
            })
            .is_ok()
        {
            self.rx = Some(rx);
        } else {
            self.failed = true;
        }
    }
}
impl crate::flyout::Content for Center {
    fn width(&self) -> f32 {
        398.
    }
    fn opened(&mut self, h: isize) {
        self.hwnd = h;
        let (area, _) = crate::display::cursor_work_area();
        self.work_h = (area.bottom - area.top) as f32;
        self.refresh();
    }
    fn period_ms(&self) -> u32 {
        15000
    }
    fn animating(&self) -> bool {
        self.stacks.transition.is_some()
    }
    fn tick(&mut self) {
        if let Some((start, _, _)) = self.stacks.transition {
            if start.elapsed().as_millis() >= 210 {
                self.stacks.transition = None;
                self.clamp_first();
            }
            return;
        }
        // 就绪消息未送达时，沿用现有节拍回收结果，避免面板永远停在读取中。
        if self.rx.is_some() {
            self.data();
            return;
        }
        if self.swipe.is_none()
            && self.stacks.open.is_none()
            && self.refreshed.elapsed().as_secs() >= 14
            && self.first == 0
            && self.expanded.is_none()
        {
            self.refresh();
        }
    }
    fn data(&mut self) {
        match self.rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((read_ok, ok, rows))) => {
                self.failed = !read_ok;
                self.clear_failed = !ok;
                self.swipe = None;
                if read_ok {
                    self.rows = rows;
                    self.stacks = StackMotion::default();
                    self.first = 0;
                    self.expanded = None;
                }
                self.rx = None;
                self.clamp_first();
            }
            // 数据库忙与真正的空列表不同，保留最后一次成功读取的通知和展开状态。
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.rx = None;
                self.failed = true;
            }
            _ => {}
        }
    }
    fn wheel(&mut self, d: i32) {
        self.stacks.transition = None;
        let visible = self.visible_rows();
        let max = max_first(&visible, self.expanded, self.budget());
        self.first = self.first.saturating_add_signed(-(d.signum() as isize)).min(max);
        self.expanded = None;
    }
    fn press(&mut self, id: u32, x: f32) {
        self.skip_click = false;
        self.swipe = (id >= 10).then_some((id, x, 0.));
    }
    fn drag(&mut self, id: u32, x: f32) {
        if let Some((key, from, dx)) = &mut self.swipe {
            if id == *key {
                *dx = (*from - x).clamp(0., 0.38);
            }
        }
    }
    fn release(&mut self, id: u32, x: f32) {
        self.drag(id, x);
        if let Some((key, _, dx)) = self.swipe.take() {
            self.skip_click = dx > 0.025;
            if key == id && dx >= 0.22 {
                self.dismiss(id);
            }
        }
    }
    fn click(&mut self, id: u32, _: f32) -> crate::flyout::Cmd {
        if std::mem::take(&mut self.skip_click) {
            return crate::flyout::Cmd::None;
        }
        match id {
            1 => self.refresh(),
            2 => return crate::flyout::Cmd::Close,
            3 => self.clear_all(),
            4 => self.wheel(120),
            5 => self.wheel(-120),
            2000..=2999 => {
                let i = (id - 2000) as usize;
                let Some(n) = self.rows.get(i) else { return crate::flyout::Cmd::None };
                let aumid = n.aumid.clone();
                let started = if focus_open_app(&aumid, &n.app) {
                    true
                } else {
                    let Some(target) = launch_target(&aumid) else { return crate::flyout::Cmd::None };
                    if !target.is_empty() {
                        crate::shell::launch_ok(&target)
                    } else {
                        activate_packaged(&aumid)
                    }
                };
                if !started {
                    return crate::flyout::Cmd::None;
                }
                self.pending_clear = Some(aumid);
                self.rows.clear();
                self.first = 0;
                self.expanded = None;
                self.stacks = StackMotion::default();
                self.load(false);
                return crate::flyout::Cmd::Close;
            }
            1000..=1999 => self.toggle((id - 1000) as usize),
            10..=999 => {
                let i = (id - 10) as usize;
                self.expanded = if self.expanded == Some(i) {
                    None
                } else {
                    let visible = self.visible_rows();
                    self.first = first_for_expanded(&visible, i, self.budget());
                    Some(i)
                };
                self.clamp_first();
            }
            _ => {}
        }
        crate::flyout::Cmd::None
    }
    fn closing(&mut self) {
        self.rows.clear();
        self.rx = None;
        crate::gfx::clear_panel_text();
    }
    fn draw(&mut self, ui: &mut crate::flyout::Ui) -> f32 {
        let w = ui.w;
        let dark = true;
        let ink = |a| if dark { (248, 250, 255, a) } else { (21, 27, 38, a) };
        ui.heading(4., 17., "通知中心", 22., Some(w - 151.));
        ui.symbol_button(1, w - 134., 17., '\u{E72C}');
        let hover = ui.hit(3, w - 113., 1., 72., 32.);
        ui.inset(w - 113., 1., 72., 32., false, hover);
        ui.smooth_label_mid(
            w - 77. - ui.smooth_label_width("全部清除", 13.) / 2.,
            17.,
            "全部清除",
            13.,
            ink(245),
            None,
        );
        ui.symbol_button(2, w - 18., 17., '\u{E711}');
        if self.rows.is_empty() {
            let label = if self.failed {
                "读取失败，请重试"
            } else if self.clear_failed {
                "清除失败，请重试"
            } else if self.rx.is_some() {
                "正在读取…"
            } else {
                "暂无可显示的通知"
            };
            ui.text_mid(8., 81., label, 14., 400, ink(180), w - 16.);
            return 130.;
        }
        let now = now_filetime();
        let mut y = 50.;
        let visible = self.visible_rows();
        let first = self.first.min(max_first(&visible, self.expanded, self.budget()));
        let take = page_capacity(&visible, first, self.expanded, self.budget()).max(1);
        let last = (first + take).min(visible.len());
        for &(i, count, child) in visible.iter().skip(first).take(take) {
            let n = &self.rows[i];
            let unfolded = self.stacks.open == Some(n.group);
            if child {
                if let Some((start, g, on)) = self.stacks.transition {
                    if g == n.group {
                        let t = crate::gfx::reveal(start.elapsed().as_secs_f32() / 0.21);
                        let amount = if on { t } else { 1. - t };
                        let step = 92. * amount;
                        if step < 85. {
                            if step > 2. {
                                ui.fill(8., y, w - 16., step, step.min(28.) * 0.5, ink(19));
                            }
                            y += step;
                            continue;
                        }
                        y -= 92. - step;
                    }
                }
            }
            let open = self.expanded == Some(i);
            let h = if open { 148. } else { 84. };
            let grouped = count > 1;
            if grouped && !unfolded {
                ui.fill(12., y + 8., w - 24., h, 17., ink(13));
                ui.fill(6., y + 4., w - 12., h, 17., ink(17));
            }
            let over = if grouped && !unfolded {
                ui.hit(1000 + i as u32, 0., y, w, h)
            } else {
                if grouped {
                    ui.hit(1000 + i as u32, 0., y, w, 30.);
                }
                ui.hit(10 + i as u32, 0., y + if grouped { 30. } else { 0. }, w, h - if grouped { 30. } else { 0. })
            };
            let dx = self
                .swipe
                .filter(|(key, _, _)| *key == 10 + i as u32 || *key == 1000 + i as u32 || *key == 2000 + i as u32)
                .map_or(0., |s| s.2 * w);
            if dx > 4. {
                ui.fill(w - dx, y + 2., dx, h - 4., 18., (242, 66, 69, 218));
                if dx > 48. {
                    ui.text_mid(w - dx * 0.5 - 13., y + h / 2., "删除", 13., 600, ink(255), 38.);
                }
            }
            ui.swipe_card(y, h, dx, |ui| {
                ui.inset(0., y, w, h, false, over);
                let app = n.app.as_str();
                let age = now.saturating_sub(n.at).max(0) / 10_000_000;
                let when = match age {
                    0..=59 => "刚刚".into(),
                    60..=3599 => format!("{} 分钟前", age / 60),
                    3600..=86399 => format!("{} 小时前", age / 3600),
                    _ => format!("{} 天前", age / 86400),
                };
                if let Some(icon) = &n.icon {
                    ui.image(icon, 12., y + 22., 40., 40.);
                } else {
                    let palette = [
                        (40, 125, 230, 245),
                        (45, 162, 126, 245),
                        (139, 91, 216, 245),
                        (212, 95, 91, 245),
                        (62, 141, 175, 245),
                    ];
                    let initial = app.chars().next().unwrap_or('·');
                    let color = palette[initial as usize % palette.len()];
                    ui.fill(12., y + 22., 40., 40., 12., color);
                    ui.outline(12., y + 22., 40., 40., 11.5, 1., ink(74));
                    let symbol = match app {
                        "日历" => Some('\u{E787}'),
                        "天气" => Some('\u{E753}'),
                        "邮件" => Some('\u{E715}'),
                        "提醒事项" => Some('\u{EA8F}'),
                        "音乐" => Some('\u{E8D6}'),
                        "文档" => Some('\u{E8A5}'),
                        _ => None,
                    };
                    if let Some(g) = symbol {
                        ui.glyph(32., y + 42., g, 21., ink(255));
                    } else {
                        let letter = initial.to_string();
                        ui.heading(32. - ui.smooth_label_width(&letter, 18.) / 2., y + 42., &letter, 18., Some(34.));
                    }
                }
                ui.smooth_label_mid(63., y + 17., app, 12., ink(195), Some(w - if grouped { 220. } else { 155. }));
                if grouped {
                    let label = if unfolded { "收起 ↑".into() } else { format!("{} 条 ↓", count) };
                    ui.fill(w - 150., y + 6., 58., 20., 10., ink(24));
                    ui.text_mid(w - 142., y + 16., &label, 12., 500, ink(235), 50.);
                }
                ui.smooth_label_mid(
                    w - 14. - ui.smooth_label_width(&when, 12.),
                    y + 17.,
                    &when,
                    12.,
                    ink(180),
                    Some(82.),
                );
                ui.heading(63., y + 39., n.lines.first().map_or("新通知", String::as_str), 15., Some(w - 78.));
                let detail = if n.lines.len() > 1 { n.lines[1..].join(" ") } else { String::new() };
                if open {
                    let full = if detail.is_empty() { n.lines.join(" ") } else { detail.clone() };
                    let mut line = String::new();
                    let mut row = 0;
                    for c in full.chars().take(170) {
                        if ui.text_w(&line, 13., 400) > w - 96. {
                            ui.text_mid(63., y + 63. + row as f32 * 19., &line, 13., 400, ink(210), w - 78.);
                            row += 1;
                            line.clear();
                            if row >= 4 {
                                break;
                            }
                        }
                        line.push(c);
                    }
                    if !line.is_empty() {
                        ui.text_mid(63., y + 63. + row as f32 * 19., &line, 13., 400, ink(210), w - 78.);
                    }
                } else {
                    ui.smooth_label_mid(63., y + 62., &detail, 13., ink(210), Some(w - 78.));
                }
                let icon_hit = ui.hit(2000 + i as u32, 0., y + 10., 64., 64.);
                if icon_hit {
                    ui.inset(0., y + 10., 64., 64., true, true);
                }
            });
            y += h + 8.;
        }
        for (id, x, label) in [(4, w - 78., "↑"), (5, w - 37., "↓")] {
            let over = ui.hit(id, x, y, 34., 28.);
            ui.inset(x, y, 34., 28., false, over);
            ui.smooth_label_mid(x + 17. - ui.smooth_label_width(label, 14.) / 2., y + 14., label, 14., ink(245), None);
        }
        ui.text_mid(
            8.,
            y + 14.,
            &format!("{} – {}  /  {}", first + 1, last, visible.len()),
            12.,
            400,
            ink(178),
            w - 94.,
        );
        y + 32.
    }
}
#[test]
fn notification_stacks_preserve_identity_and_order() {
    use crate::flyout::Content;
    let mut c = Center::new();
    for group in [0, 1, 0, 2, 1, 0] {
        c.rows.push(Notice {
            group,
            app: "same".into(),
            aumid: String::new(),
            toast_id: 0,
            tag: String::new(),
            toast_group: String::new(),
            at: 0,
            lines: vec![],
            icon: None,
        });
    }
    assert_eq!(c.visible_rows(), vec![(0, 3, false), (1, 2, false), (3, 1, false)]);
    c.click(1000, 0.);
    assert_eq!(c.visible_rows().iter().map(|r| r.0).collect::<Vec<_>>(), [0, 2, 5, 1, 3]);
    c.click(1000, 0.);
    c.stacks.transition = None;
    c.wheel(120);
    assert_eq!(c.visible_rows().len(), 3);
    assert!(!c.animating());
}
#[test]
fn notification_read_failure_and_clear_failure_keeps_retryable_state() {
    use crate::flyout::Content;
    let mut c = Center::new();
    c.rows.push(Notice {
        group: 0,
        app: "QQ".into(),
        aumid: String::new(),
        toast_id: 0,
        tag: String::new(),
        toast_group: String::new(),
        at: 1,
        lines: vec![],
        icon: None,
    });
    c.expanded = Some(0);
    let (tx, rx) = std::sync::mpsc::channel();
    c.rx = Some(rx);
    tx.send((false, true, Vec::new())).unwrap();
    c.data();
    assert!(c.failed && c.rx.is_none() && c.expanded == Some(0) && c.rows.len() == 1);
    let (tx, rx) = std::sync::mpsc::channel();
    c.rx = Some(rx);
    c.tick();
    assert!(c.rx.is_some() && c.rows.len() == 1);
    tx.send((true, true, Vec::new())).unwrap();
    c.tick();
    assert!(!c.failed && c.rx.is_none() && c.rows.is_empty() && c.expanded.is_none());
}

#[test]
fn notification_page_capacity_and_expansion_keep_rows_visible() {
    let visible: Vec<(usize, usize, bool)> = (0..10).map(|i| (i, 1, false)).collect();
    let budget = ROW_H * 4.;
    assert_eq!(page_capacity(&visible, 0, None, budget), 4);
    assert_eq!(max_first(&visible, None, budget), 6);
    assert_eq!(first_for_expanded(&visible, 6, budget), 4);
    assert_eq!(page_capacity(&visible, 4, Some(6), budget), 3);
    assert_eq!(max_first(&visible, Some(6), budget), 6);
    assert!(page_capacity(&visible, 6, Some(6), budget) >= 1);
}

#[test]
fn swipe_deletes_only_the_swiped_toast() {
    use crate::flyout::Content;
    let mut c = Center::new();
    for (toast_id, at) in [(1, 1), (2, 2)] {
        c.rows.push(Notice {
            group: toast_id as usize,
            app: "日历".into(),
            aumid: format!("app{toast_id}"),
            toast_id,
            tag: String::new(),
            toast_group: String::new(),
            at,
            lines: vec![],
            icon: None,
        });
    }
    c.press(10, 0.8);
    c.release(10, 0.71);
    c.click(10, 0.71);
    assert_eq!(c.rows.len(), 2);
    c.press(10, 0.8);
    c.release(10, 0.3);
    c.click(10, 0.3);
    assert_eq!(c.rows.len(), 1);
    assert_eq!(c.rows[0].toast_id, 2);
    assert!(c.expanded.is_none());
}
#[test]
fn swipe_on_collapsed_group_deletes_all_of_its_toasts() {
    use crate::flyout::Content;
    let mut c = Center::new();
    for (toast_id, group) in [(1, 0), (2, 0), (3, 1)] {
        c.rows.push(Notice {
            group,
            app: "日历".into(),
            aumid: format!("app{group}"),
            toast_id,
            tag: String::new(),
            toast_group: String::new(),
            at: toast_id,
            lines: vec![],
            icon: None,
        });
    }
    c.press(1000, 0.8);
    c.release(1000, 0.3);
    c.click(1000, 0.3);
    assert_eq!(c.rows.len(), 1);
    assert_eq!(c.rows[0].toast_id, 3);
}
#[test]
fn safe_text_only() {
    assert_eq!(
        text_nodes("<toast><text id='1'>A &amp; B</text><text>你好</text><action content='x'/></toast>"),
        vec!["A & B", "你好"]
    );
    assert!(text_nodes("<image src='https://example.invalid'/>").is_empty());
}
#[test]
#[ignore]
fn center_layout() {
    use crate::flyout::Content;
    let mut c = Center::new();
    for (i, (app, head, text)) in [
        ("日历", "项目例会", "下午 2:00 – 2:30"),
        ("天气", "杭州 · 小雨", "预计 15 分钟后降雨逐渐减弱。"),
        ("邮件", "设计评审", "本周产品设计更新及测试反馈。"),
        ("提醒事项", "准备明天的演示", "今天 18:00"),
        ("音乐", "已加入播放列表", "轻音乐"),
        ("文档", "保存成功", "草稿"),
    ]
    .into_iter()
    .enumerate()
    {
        c.rows.push(Notice {
            group: i,
            app: app.into(),
            aumid: String::new(),
            toast_id: i as i64,
            tag: String::new(),
            toast_group: String::new(),
            icon: None,
            at: now_filetime() - i as i64 * 600000000,
            lines: vec![head.into(), text.into()],
        });
    }
    unsafe {
        let _ =
            windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    let (w, h, p) = crate::flyout::snapshot(&mut c, 1.);
    assert!(crate::gfx::save_png(concat!(env!("CARGO_MANIFEST_DIR"), "/target/center.png"), w, h, &p));
    c.wheel(-120);
    assert_eq!(c.first, 1);
    c.click(11, 0.);
    assert_eq!(c.expanded, Some(1));
    assert!(crate::flyout::snapshot(&mut c, 1.).1 > h);
    c.click(3, 0.);
    assert!(c.rows.is_empty());
}
#[test]
#[ignore]
fn shared_notification_cursor_survives_monitor_removal() {
    let first = Seen::load();
    let second = Seen::load();
    let stamp = now_filetime() + 100;
    first.borrow_mut().mark("Chat.probe", stamp);
    assert!(second.borrow().at("CHAT.probe") >= stamp);
    drop(first);
    drop(second);
    assert!(Seen::load().borrow().at("Chat.Probe") >= stamp);
}

#[test]
#[ignore]
fn notification_probe() {
    let rows = read_rows(true).expect("unavailable notification database");
    println!("{} entries, {} with text", rows.len(), rows.iter().filter(|n| !n.lines.is_empty()).count());
    assert!(rows.len() <= 60 && rows.windows(2).all(|v| v[0].at >= v[1].at));
}

pub struct Seen {
    map: HashMap<String, i64>,
    baseline: i64,
}

pub fn now_filetime() -> i64 {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    (unix / 100) as i64 + 116_444_736_000_000_000
}

impl Seen {
    // 所有屏幕只维护一份已读游标。最后一个 Dock 关闭后再释放。
    pub fn load() -> std::rc::Rc<std::cell::RefCell<Seen>> {
        use std::{
            cell::RefCell,
            rc::{Rc, Weak},
        };
        thread_local! {static LIVE: RefCell<Weak<RefCell<Seen>>> = const { RefCell::new(Weak::new()) };}
        LIVE.with_borrow_mut(|slot| {
            if let Some(live) = slot.upgrade() {
                return live;
            }
            let mut map: HashMap<_, _> = crate::config::read_notification_marks()
                .ok()
                .flatten()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(k, v)| Some((k.to_lowercase(), v.as_i64()?)))
                .collect();
            let baseline = *map.entry("*".into()).or_insert_with(|| {
                let now = now_filetime();
                let _ = crate::config::mark_notification("*", now);
                now
            });
            let live = Rc::new(RefCell::new(Seen { map, baseline }));
            *slot = Rc::downgrade(&live);
            live
        })
    }

    pub fn at(&self, app: &str) -> i64 {
        self.map.get(&app.to_lowercase()).copied().unwrap_or(self.baseline)
    }

    pub fn mark(&mut self, app: &str, at: i64) {
        let key = app.to_lowercase();
        let at = at.max(now_filetime());
        self.map.insert(key.clone(), at);
        let _ = crate::config::mark_notification(&key, at);
    }
}
