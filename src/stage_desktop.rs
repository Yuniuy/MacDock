//! Explicit opt-in Windows UI regressions. These tests never switch the input
//! desktop or synthesize user input. All actions target windows created here.
use crate::shell;
use windows::{
    core::PCWSTR,
    Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId},
};

pub(crate) struct Desktop {
    previous: HDESK,
    handle: HDESK,
}
impl Desktop {
    pub(crate) fn isolated() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = shell::wide(&format!("MacDock-Test-{}-{seq}", std::process::id()));
        unsafe {
            let previous = GetThreadDesktop(GetCurrentThreadId()).unwrap();
            let handle = CreateDesktopW(
                PCWSTR(name.as_ptr()),
                None,
                None,
                DESKTOP_CONTROL_FLAGS(0),
                0x10000000,
                None,
            )
            .unwrap();
            assert_ne!(previous, handle);
            let desktop = Self { previous, handle };
            SetThreadDesktop(handle).unwrap();
            assert_eq!(GetThreadDesktop(GetCurrentThreadId()).unwrap(), handle);
            desktop
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            let _ = SetThreadDesktop(self.previous);
            let _ = CloseDesktop(self.handle);
        }
    }
}
