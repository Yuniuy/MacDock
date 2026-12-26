//! Desktop feature gates. Unknown builds use the portable, documented shell paths.
use std::sync::OnceLock;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Desktop {
    pub rounded: bool,
    pub borderless: bool,
    pub spaces: bool,
}

fn capabilities(build: u32) -> Desktop {
    Desktop {
        rounded: build >= 22000,
        // Keep 19045 on wallpaper glass. Never ask for a bordered capture.
        borderless: build >= 22000,
        // Private shell interfaces have changed vtable layout even with matching IDs.
        spaces: (26100..27000).contains(&build),
    }
}

pub(crate) fn build_number() -> u32 {
    #[link(name = "ntdll")]
    extern "system" { fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32; }
    let mut info = OSVERSIONINFOW::default();
    info.dwOSVersionInfoSize = std::mem::size_of_val(&info) as u32;
    if unsafe { RtlGetVersion(&mut info) } == 0 {info.dwBuildNumber} else {0}
}

pub(crate) fn desktop() -> Desktop {
    #[cfg(test)]
    if std::env::var_os("MACDOCK_TEST_WIN10").is_some() { return capabilities(19045); }
    static CAPS: OnceLock<Desktop> = OnceLock::new();
    *CAPS.get_or_init(|| capabilities(build_number()))
}

#[test]
#[ignore = "exercise Win10 feature selection without opening real windows"]
fn win10_fallback() {
    assert!(std::env::var_os("MACDOCK_TEST_WIN10").is_some());
    assert!(!desktop().borderless && !desktop().rounded && !desktop().spaces);
    assert!(crate::backdrop::Backdrop::new(Default::default(), false).is_none());
    assert!(crate::spaces::Spaces::read().is_none());
}

#[test]
fn desktop_build_matrix() {
    for build in [0, 19041, 19045, 20348] {
        let d = capabilities(build);
        assert!(!d.rounded && !d.borderless && !d.spaces);
    }
    for build in [22000, 22631, 26100, 26300, 27000] {
        let d = capabilities(build);
        assert!(d.rounded && d.borderless);
        assert_eq!(d.spaces, matches!(build, 26100 | 26300));
    }
}
