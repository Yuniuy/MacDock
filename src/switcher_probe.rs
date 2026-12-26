//! Opt-in Windows desktop probe. Only count our switcher's private messages.
//! Run individually, with no user input. All configuration is process-local.
use std::{
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::{Duration, Instant},
};
use windows::{
    core::w,
    Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};
static FORWARD: AtomicUsize = AtomicUsize::new(0);
static REVERSE: AtomicUsize = AtomicUsize::new(0);
static NATIVE: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn dispatched(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 && w.0 == PM_REMOVE.0 as usize {
        let m = &*(l.0 as *const MSG);
        if m.message == WM_APP + 1 {
            if m.wParam.0 == 1 {
                REVERSE.fetch_add(1, Relaxed);
            } else {
                FORWARD.fetch_add(1, Relaxed);
            }
        }
    }
    CallNextHookEx(None, code, w, l)
}
unsafe fn pause(ms: u64) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&m);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[test]
#[ignore = "temporary test windows for switcher_live only"]
fn probe_windows() {
    if std::env::var_os("MD_TEMP_WINDOWS").is_none() {
        return;
    }
    unsafe {
        let mut windows = Vec::new();
        for i in 0..1 {
            let h = CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("MacDock temporary switch test"),
                WS_OVERLAPPEDWINDOW,
                100 + 100 * i,
                160,
                320,
                160,
                None,
                None,
                GetModuleHandleW(None).unwrap(),
                None,
            )
            .unwrap();
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
            windows.push(h);
        }
        let until = Instant::now() + Duration::from_secs(14);
        while Instant::now() < until && windows.iter().any(|h| IsWindow(*h).as_bool()) {
            pause(5);
        }
    }
}
unsafe fn keys(seq: &[(VIRTUAL_KEY, bool)]) {
    let list: Vec<_> = seq
        .iter()
        .map(|(key, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: *key,
                    dwFlags: if *up {
                        KEYEVENTF_KEYUP
                    } else {
                        KEYBD_EVENT_FLAGS(0)
                    },
                    ..Default::default()
                },
            },
        })
        .collect();
    assert_eq!(
        SendInput(&list, std::mem::size_of::<INPUT>() as i32),
        list.len() as u32
    );
}
#[test]
#[ignore = "sends actual Windows shortcuts, run only on an idle interactive desktop"]
fn switcher_live() {
    use windows::Win32::UI::Accessibility::*;
    unsafe extern "system" fn switched(
        _: HWINEVENTHOOK,
        _: u32,
        _: HWND,
        _: i32,
        _: i32,
        _: u32,
        _: u32,
    ) {
        NATIVE.fetch_add(1, Relaxed);
    }
    unsafe {
        let original = GetForegroundWindow();
        struct Restore(HWND);
        impl Drop for Restore {
            fn drop(&mut self) {
                unsafe {
                    let _ = SetForegroundWindow(self.0);
                }
            }
        }
        let _restore = Restore(original);
        crate::switcher::start();
        pause(900);
        let mut h = HWND::default();
        loop {
            h = FindWindowExW(None, h, w!("MacDockSwitcher"), None).unwrap();
            if crate::shell::window_pid(h) == std::process::id() {
                break;
            }
        }
        let hook = SetWindowsHookExW(
            WH_GETMESSAGE,
            Some(dispatched),
            None,
            GetWindowThreadProcessId(h, None),
        )
        .unwrap();
        let native = SetWinEventHook(
            0x14,
            0x14,
            None,
            Some(switched),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        assert!(!native.is_invalid());
        let root = std::env::temp_dir().join(format!("switch-test-fixture-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut children = vec![];
        for name in [
            "WindowFixtureA.exe",
            "WindowFixtureB.exe",
            "WindowFixtureC.exe",
        ] {
            let exe = root.join(name);
            std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            let child = std::process::Command::new(&exe)
                .env("MD_TEMP_WINDOWS", "1")
                .args(["--ignored", "--exact", "switcher_probe::probe_windows"])
                .spawn()
                .unwrap();
            children.push((child, exe));
            pause(250);
        }
        let owned = || {
            children
                .iter()
                .any(|(c, _)| c.id() == crate::shell::window_pid(GetForegroundWindow()))
        };
        let idle = || {
            [VK_MENU, VK_CONTROL, VK_LWIN, VK_RWIN, VK_SHIFT, VK_TAB]
                .iter()
                .all(|v| GetAsyncKeyState(v.0 as i32) >= 0)
        };
        assert!(owned() && idle(), "test window not active or keys held");
        keys(&[(VK_TAB, false), (VK_TAB, true)]);
        pause(80);
        assert_eq!(FORWARD.load(Relaxed) + REVERSE.load(Relaxed), 0);
        let mut changes = 0;
        for i in 0..60 {
            assert!(
                owned() && idle(),
                "focus left test windows or keys held at {i}"
            );
            let old = GetForegroundWindow();
            let mut seq = vec![(VK_LMENU, false), (VK_TAB, false)];
            if i % 3 == 0 {
                seq.extend([
                    (VK_TAB, true),
                    (VK_TAB, false),
                    (VK_TAB, true),
                    (VK_LSHIFT, false),
                    (VK_TAB, false),
                    (VK_TAB, true),
                    (VK_LSHIFT, true),
                    (VK_LMENU, true),
                ]);
            } else if i % 3 == 1 {
                seq.extend([(VK_LMENU, true), (VK_TAB, true)]);
            } else {
                seq.extend([(VK_TAB, true), (VK_LMENU, true)]);
            }
            keys(&seq);
            pause(if i % 10 == 9 { 150 } else { 45 });
            changes += usize::from(GetForegroundWindow() != old);
        }
        pause(500);
        println!(
            "forward={} reverse={} native_switch_start={} foreground_changes={changes}",
            FORWARD.load(Relaxed),
            REVERSE.load(Relaxed),
            NATIVE.load(Relaxed)
        );
        if owned() && idle() {
            keys(&[
                (VK_LWIN, false),
                (VK_TAB, false),
                (VK_TAB, true),
                (VK_LWIN, true),
            ]);
            pause(600);
            let cls = crate::class_of(GetForegroundWindow());
            println!("Win+Tab foreground class={cls}");
            if matches!(
                cls.as_str(),
                "MultitaskingViewFrame"
                    | "XamlExplorerHostIslandWindow"
                    | "Windows.UI.Core.CoreWindow"
            ) && idle()
            {
                keys(&[
                    (VK_LWIN, false),
                    (VK_TAB, false),
                    (VK_TAB, true),
                    (VK_LWIN, true),
                ]);
                pause(500);
            }
        }
        UnhookWindowsHookEx(hook).unwrap();
        let _ = UnhookWinEvent(native);
        for w in crate::shell::Shell::default().app_windows() {
            if children
                .iter()
                .any(|(c, _)| crate::shell::window_pid(w.hwnd) == c.id())
            {
                let _ = PostMessageW(w.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        for (mut c, path) in children {
            let _ = c.wait();
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_dir(root);
        let _ = SetForegroundWindow(original);
        assert_eq!(
            (
                FORWARD.load(Relaxed),
                REVERSE.load(Relaxed),
                NATIVE.load(Relaxed)
            ),
            (80, 20, 0)
        );
        assert!(changes > 0);
    }
}
