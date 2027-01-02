//! 窗口身份、暂停标记和还原位置。只允许在 HWND 和 PID 同时匹配时操作窗口。
use crate::shell;
use windows::core::w;
use windows::Win32::Foundation::{BOOL, HANDLE, HWND, LPARAM, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::*;

pub(super) const MARK: windows::core::PCWSTR = w!("MacDock.Stage.v1.parked");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Id(pub(super) HWND, pub(super) u32);
impl Id {
    pub(super) fn valid(self) -> bool {
        self.1 != 0 && shell::window_pid(self.0) == self.1
    }
    pub(super) fn marked(self) -> bool {
        self.valid() && unsafe { GetPropW(self.0, MARK).0 as usize == self.1 as usize }
    }
    /// 标记只代表已投递停放请求。预览接管前还必须确认窗口确实已最小化。
    pub(super) fn parked(self) -> bool {
        self.marked() && unsafe { IsIconic(self.0).as_bool() }
    }
    pub(super) fn park(self) {
        self.park_after(false);
    }
    pub(super) fn park_after(self, restoring: bool) {
        unsafe {
            // When an asynchronous restore is already in this window's queue,
            // another minimize must follow it even while IsIconic is still true.
            if !self.valid() || (!restoring && IsIconic(self.0).as_bool()) || self.marked() || !eligible(self.0) {
                return;
            }
            // The property dies with this HWND. A reused handle cannot inherit the marker.
            if SetPropW(self.0, MARK, HANDLE(self.1 as usize as *mut _)).is_ok() {
                if !ShowWindowAsync(self.0, SW_SHOWMINNOACTIVE).as_bool() {
                    let _ = RemovePropW(self.0, MARK);
                }
            }
        }
    }
    pub(super) fn release(self) {
        if !self.marked() {
            return;
        }
        unsafe {
            // Queue even if the preceding async minimize hasn't reached the other UI thread.
            if ShowWindowAsync(self.0, SW_SHOWNOACTIVATE).as_bool() {
                let _ = RemovePropW(self.0, MARK);
            }
        }
    }
    // Snap Assist 等外部恢复路径专用：只摘停放标记，由 Windows 决定窗口去向。
    pub(super) fn unmark(self) {
        if self.marked() {
            unsafe {
                let _ = RemovePropW(self.0, MARK);
            }
        }
    }
}
pub(super) unsafe fn eligible(h: HWND) -> bool {
    let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
    ex & (WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 == 0
        && GetWindowLongW(h, GWL_STYLE) as u32 & WS_MINIMIZEBOX.0 != 0
        && GetWindow(h, GW_OWNER).map_or(true, |o| o.is_invalid())
        && IsWindowVisible(h).as_bool()
        && IsWindowEnabled(h).as_bool()
        && !IsHungAppWindow(h).as_bool()
}
pub(crate) fn recover() {
    unsafe extern "system" fn visit(h: HWND, _: LPARAM) -> BOOL {
        let pid = GetPropW(h, MARK).0 as usize;
        if pid != 0 && pid <= u32::MAX as usize {
            Id(h, pid as u32).release();
        }
        true.into()
    }
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(0));
    }
}
pub(crate) fn parked(h: HWND) -> bool {
    let pid = unsafe { GetPropW(h, MARK) }.0 as usize;
    pid != 0 && pid == shell::window_pid(h) as usize
}
#[derive(Clone)]
pub(super) struct Entry {
    pub(super) id: Id,
    pub(super) bounds: RECT,
    pub(super) title: String,
    pub(super) app: String,
    pub(super) layout: Option<WINDOWPLACEMENT>,
}
impl Entry {
    pub(super) fn remember(&mut self) {
        if !self.id.valid() || self.id.marked() {
            return;
        }
        unsafe {
            if IsIconic(self.id.0).as_bool() {
                return;
            }
            let mut place =
                WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(self.id.0, &mut place).is_ok() {
                self.layout = Some(place);
            }
            let mut r = RECT::default();
            if GetWindowRect(self.id.0, &mut r).is_ok() {
                self.bounds = r;
            }
        }
    }
    pub(super) fn restore(&self) {
        if !self.id.marked() {
            return;
        }
        // Leave a window restored by the user alone. Only repair drift in a
        // parked window, retaining Win32's normal placement and maximize flag.
        unsafe {
            let minimized = IsIconic(self.id.0).as_bool();
            // A normal window that became maximized during takeoff has
            // already been shown externally. SW_SHOWNOACTIVATE would undo
            // that decision. For an unchanged window still waiting for an
            // async minimize, keep the paired restore below.
            if !minimized
                && self.layout.is_some_and(|p| p.showCmd != SW_SHOWMAXIMIZED.0 as u32)
                && IsZoomed(self.id.0).as_bool()
            {
                let _ = RemovePropW(self.id.0, MARK);
                return;
            }
            if let Some(saved) = self.layout.filter(|_| minimized) {
                let mut now = WINDOWPLACEMENT { length: saved.length, ..Default::default() };
                if GetWindowPlacement(self.id.0, &mut now).is_ok()
                    && (now.rcNormalPosition != saved.rcNormalPosition
                        || ((now.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0)
                            != (saved.showCmd == SW_SHOWMAXIMIZED.0 as u32))
                {
                    now.rcNormalPosition = saved.rcNormalPosition;
                    now.flags = WPF_ASYNCWINDOWPLACEMENT;
                    now.showCmd = if saved.showCmd == SW_SHOWMAXIMIZED.0 as u32 {
                        saved.showCmd
                    } else {
                        SW_SHOWNOACTIVATE.0 as u32
                    };
                    if SetWindowPlacement(self.id.0, &now).is_ok() {
                        let _ = RemovePropW(self.id.0, MARK);
                        return;
                    }
                }
            }
        }
        self.id.release();
    }
}
