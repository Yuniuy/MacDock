//! Windows 分屏（贴靠）判定。命中系统贴靠布局（IsWindowArranged）、半屏或四分磁贴的窗口豁免台前调度停放。
use std::sync::OnceLock;

use windows::core::{s, w};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

// 可见边框与工作区磁贴边的对齐容差（物理像素）。
const TOL: i32 = 12;

fn near(a: i32, b: i32) -> bool {
    (a - b).abs() <= TOL
}

type IsWindowArranged = unsafe extern "system" fn(HWND) -> i32;

// Win11 的窗口贴靠布局会把窗口标记为 arranged；拖动分屏分隔线后比例变化，几何判定会失效，
// 这个标志仍然保留。旧系统没有该导出时返回 None，继续走几何判定。
fn arranged(h: HWND) -> Option<bool> {
    static PROC: OnceLock<Option<IsWindowArranged>> = OnceLock::new();
    let proc = *PROC.get_or_init(|| unsafe {
        let user32 = GetModuleHandleW(w!("user32.dll")).ok()?;
        let p = GetProcAddress(user32, s!("IsWindowArranged"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, IsWindowArranged>(p))
    });
    proc.map(|f| unsafe { f(h) != 0 })
}

// b 是否对齐 work（工作区）的半屏或四分磁贴。占满整个工作区的最大化窗口不算分屏。
pub(super) fn snapped(b: RECT, work: RECT) -> bool {
    let (w, h) = (work.right - work.left, work.bottom - work.top);
    if w <= 4 * TOL || h <= 4 * TOL {
        return false;
    }
    let mid_x = work.left + w / 2;
    let mid_y = work.top + h / 2;
    let tiles = [
        RECT { left: work.left, top: work.top, right: mid_x, bottom: work.bottom },
        RECT { left: mid_x, top: work.top, right: work.right, bottom: work.bottom },
        RECT { left: work.left, top: work.top, right: work.right, bottom: mid_y },
        RECT { left: work.left, top: mid_y, right: work.right, bottom: work.bottom },
        RECT { left: work.left, top: work.top, right: mid_x, bottom: mid_y },
        RECT { left: mid_x, top: work.top, right: work.right, bottom: mid_y },
        RECT { left: work.left, top: mid_y, right: mid_x, bottom: work.bottom },
        RECT { left: mid_x, top: mid_y, right: work.right, bottom: work.bottom },
    ];
    tiles
        .iter()
        .any(|t| near(b.left, t.left) && near(b.top, t.top) && near(b.right, t.right) && near(b.bottom, t.bottom))
}

fn matches(arranged: Option<bool>, b: RECT, work: RECT) -> bool {
    arranged == Some(true) || snapped(b, work)
}

// 用窗口的 DWM 可见边框和它所在监视器的工作区做判定。
pub(super) fn window(h: HWND) -> bool {
    unsafe {
        let mut b = RECT::default();
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut b as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_err()
            && GetWindowRect(h, &mut b).is_err()
        {
            return false;
        }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut info).as_bool()
            && matches(arranged(h), b, info.rcWork)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
        RECT { left: x, top: y, right: x + w, bottom: y + h }
    }
    const WORK: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };

    #[test]
    fn halves_and_quarters_match() {
        assert!(snapped(rect(0, 0, 960, 1040), WORK));
        assert!(snapped(rect(960, 0, 960, 1040), WORK));
        assert!(snapped(rect(0, 0, 1920, 520), WORK));
        assert!(snapped(rect(0, 520, 1920, 520), WORK));
        assert!(snapped(rect(0, 0, 960, 520), WORK));
        assert!(snapped(rect(960, 520, 960, 520), WORK));
        // 贴靠窗口的可见边框允许少量偏差。
        assert!(snapped(rect(0, 0, 962, 1032), WORK));
    }

    #[test]
    fn ordinary_and_maximized_do_not_match() {
        // 占满工作区的最大化窗口不在豁免范围内。
        assert!(!snapped(WORK, WORK));
        // 普通浮动窗口。
        assert!(!snapped(rect(100, 100, 800, 600), WORK));
        // 半尺寸但未贴边。
        assert!(!snapped(rect(40, 30, 960, 1040), WORK));
        // Snap Layouts 三等分不在豁免范围内。
        assert!(!snapped(rect(0, 0, 640, 1040), WORK));
        // 非零原点的工作区（副屏）。
        let side = RECT { left: 1920, top: 0, right: 3840, bottom: 1080 };
        assert!(snapped(rect(1920, 0, 960, 1080), side));
        assert!(!snapped(rect(0, 0, 960, 1040), side));
    }

    #[test]
    fn arranged_windows_are_exempt_at_any_split_ratio() {
        // 拖动分屏分隔线后的两侧宽度（非精确半屏）。
        let left = rect(0, 0, 781, 1040);
        let right = rect(781, 0, 755, 1040);
        assert!(matches(Some(true), left, WORK));
        assert!(matches(Some(true), right, WORK));
        // 普通窗口和最大化窗口不算分屏。
        assert!(!matches(Some(false), rect(100, 100, 800, 600), WORK));
        assert!(!matches(Some(false), WORK, WORK));
        // 旧系统无 IsWindowArranged 时回退到几何判定。
        assert!(matches(None, rect(0, 0, 960, 1040), WORK));
        assert!(!matches(None, left, WORK));
    }
}
