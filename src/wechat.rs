//! A closed WeChat window can still belong to a live tray session. A normal
//! Dock click must not run its executable a second time in that case.
use crate::{shell, tray};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

fn client(path: &str) -> bool {
    let name = path.rsplit(['\\', '/']).next().unwrap_or_default();
    matches!(name.to_ascii_lowercase().as_str(), "weixin.exe" | "wechat.exe")
}

pub fn is_client(spec: &str, exe: Option<&str>) -> bool {
    if let Some(path) = exe.filter(|s| s.to_ascii_lowercase().ends_with(".exe")) {
        return client(path);
    }
    if client(spec) { return true; }
    let lower = spec.to_lowercase();
    let leaf = lower.rsplit(['\\', '/']).next().unwrap_or_default();
    if matches!(leaf, "微信.lnk" | "微信（电脑版）.lnk" | "wechat.lnk" | "weixin.lnk") { return true; }
    if !lower.starts_with("shell:appsfolder\\") { return false; }
    matches!(leaf, "wechat" | "weixin" | "tencent.wechat" | "tencent.weixin" | "tencent.wechatapp")
        || leaf.starts_with("tencent.wechat_") || leaf.starts_with("tencent.weixin_")
}

fn class(hwnd: HWND) -> String {
    let mut text = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut text) };
    String::from_utf16_lossy(&text[..n.max(0) as usize])
}

fn tray_class(cls: &str) -> bool {
    (cls.starts_with("Qt") && cls.ends_with("WxTrayIconMessageWindowClass"))
        || matches!(cls, "WeChatTrayWnd" | "WeChatTrayIconWindow")
}

pub fn is_tray_receiver(hwnd: u32) -> bool {
    let h = HWND(hwnd as usize as *mut _);
    tray_class(&class(h)) && shell::exe_name(shell::window_pid(h)).is_some_and(|exe| client(&exe))
}

fn qt_main(cls: &str) -> bool {
    cls.starts_with("Qt") && cls.ends_with("QWindowIcon")
}

fn main_caption(hwnd: HWND) -> bool {
    let mut title = [0u16; 16];
    let n = unsafe { GetWindowTextW(hwnd, &mut title) };
    matches!(String::from_utf16_lossy(&title[..n.max(0) as usize]).as_str(), "微信" | "WeChat" | "Weixin")
}

#[derive(Default, Clone, Copy)]
pub struct Session {
    pid: u32,
    main: Option<HWND>,
    tray: Option<HWND>,
}

impl Session {
    fn record(&mut self, pid: u32, hwnd: HWND, tray: bool) {
        if self.pid != 0 && self.pid != pid {
            // Several sessions: let the user pick in the tray instead of guessing.
            self.pid = u32::MAX;
            self.main = None;
            self.tray = None;
        } else if tray {
            self.pid = pid;
            self.tray = Some(hwnd);
        } else if self.main.is_none() || unsafe { IsWindowVisible(hwnd) }.as_bool() {
            self.pid = pid;
            self.main = Some(hwnd);
        }
    }

    fn owns(&self, h: HWND) -> bool {
        self.pid != 0 && self.pid != u32::MAX && shell::window_pid(h) == self.pid
            && shell::exe_name(self.pid).is_some_and(|name| client(&name))
    }

    /// Return false when the regular notification area panel is needed.
    pub fn restore(&self) -> bool {
        let main = self.main.filter(|&h| self.owns(h));
        if let Some(h) = main {
            if unsafe { IsWindowVisible(h) }.as_bool() {
                shell::activate(h);
                return true;
            }
        }
        // The Qt client manages its own hidden state. Prefer its registered tray action.
        if self.tray.is_some() {
            return self.invoke_tray();
        }
        if let Some(h) = main {
            if unsafe { ShowWindowAsync(h, SW_SHOW) }.as_bool() {
                shell::activate(h);
                return true;
            }
        }
        false
    }

    // Only a current, unambiguous icon registration from the same client may be used.
    pub fn invoke_tray(&self) -> bool {
        let Some(h) = self.tray else { return false };
        if !self.owns(h) || !tray_class(&class(h)) { return false; }
        tray::invoke_registered(h, self.pid)
    }
}

pub fn find(spec: &str, exe: Option<&str>) -> Option<Session> {
    if !is_client(spec, exe) { return None; }
    unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> BOOL {
        (*(lp.0 as *mut Vec<HWND>)).push(h);
        true.into()
    }
    let mut handles = Vec::<HWND>::new();
    unsafe { EnumWindows(Some(collect), LPARAM(&mut handles as *mut _ as isize)).ok()?; }
    let mut shell = shell::Shell::default();
    let mut result = Session::default();
    let expected = [exe, Some(spec)].into_iter().flatten()
        .find(|e| client(e) && std::path::Path::new(e).is_absolute());
    for h in handles {
        let cls = class(h);
        let tray = tray_class(&cls);
        let legacy = cls == "WeChatMainWndForPC";
        if !tray && !legacy && !qt_main(&cls) { continue; }
        let pid = shell::window_pid(h);
        let Some(path) = shell.process_info(pid).0 else { continue };
        if !client(&path) || expected.is_some_and(|s| !s.eq_ignore_ascii_case(&path)) { continue; }
        if !tray {
            if !legacy && !main_caption(h) { continue; }
            unsafe {
                if GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid())
                    || GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 { continue; }
            }
        }
        result.record(pid, h, tray);
    }
    (result.pid != 0).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_shortcuts_and_package_ids_without_matching_wecom() {
        assert!(is_client(r"D:\聊天\Weixin.exe", None));
        assert!(is_client("custom.lnk", Some(r"C:\Apps\WECHAT.EXE")));
        assert!(is_client(r"shell:AppsFolder\Tencent.WeChat_abcd!App", None));
        assert!(is_client("微信.lnk", None));
        assert!(!is_client("企业微信.lnk", None));
        assert!(!is_client("微信.lnk", Some("WXWork.exe")));
        assert!(!is_client("WeChatAppEx.exe", None));
        assert!(!is_client("WeixinUpdate.exe", None));
        assert!(!is_client(r"shell:AppsFolder\Tencent.WeChatWork", None));
        assert!(tray_class("Qt51514WxTrayIconMessageWindowClass"));
        assert!(qt_main("Qt51514QWindowIcon"));
        assert!(!qt_main("Qt51514QWindowToolSaveBits"));
    }

    #[test]
    fn tray_only_is_a_session_and_ambiguous_instances_never_auto_activate() {
        let mut session = Session::default();
        let h = HWND(1usize as _);
        session.record(20, h, true);
        assert_eq!(session.tray, Some(h));
        assert!(session.main.is_none());
        session.record(20, h, false);
        assert_eq!(session.main, Some(h));
        session.record(30, h, true);
        assert!(session.tray.is_none() && session.main.is_none());
        assert!(!session.restore());
    }
}
