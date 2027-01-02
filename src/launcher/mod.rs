//! 启动台、应用列表和 Spotlight。共享面板生命周期由 flyout 管理。
pub(crate) mod apps;
pub(crate) mod catalog;
mod history;
pub(crate) mod launchpad;
mod search;
pub(crate) mod spotlight;

/// The caret blinks at this half period, as on macOS.
const BLINK_MS: u128 = 530;
/// Results fade and settle in this long after the search changes.
const RESULTS_IN_MS: f32 = 200.0;

// 三个输入框用同一个半周期，提交或重新聚焦时从可见帧开始。
fn caret_visible(elapsed_ms: u128) -> bool {
    elapsed_ms % (2 * BLINK_MS) < BLINK_MS
}

#[test]
fn caret_blinks_at_half_period_boundaries() {
    assert!(caret_visible(0));
    assert!(caret_visible(BLINK_MS - 1));
    assert!(!caret_visible(BLINK_MS));
    assert!(!caret_visible(2 * BLINK_MS - 1));
    assert!(caret_visible(2 * BLINK_MS));
}

fn ease_out(t: f32) -> f32 {
    crate::gfx::reveal(t)
}

// 调试日志只写操作与错误种类，不能包含用户的程序名、文件路径或分组内容。
fn storage_result<T>(operation: &'static str, result: std::io::Result<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            let line: Vec<_> = format!("MacDock launcher {operation}: {:?}\n\0", error.kind()).encode_utf16().collect();
            // SAFETY: UTF-16 以 NUL 结尾，缓冲区在同步调用结束前保持有效。
            unsafe {
                windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(windows::core::PCWSTR(line.as_ptr()));
            }
            None
        }
    }
}
