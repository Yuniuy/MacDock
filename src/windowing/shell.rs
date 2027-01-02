//! Shell glue: app windows, process identity, display names, icons, launching and activation.
//! A port of Shell.cs, same rules for which windows count as apps.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use tiny_skia::{IntSize, Pixmap};
use windows::core::{Interface, BSTR, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, SIZE};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{DeleteObject, GetObjectW, BITMAP, HBITMAP};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand, PKEY_Link_TargetParsingPath,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IPropertyStore, SHGetPropertyStoreForWindow, SHGetPropertyStoreFromParsingName, GPS_DEFAULT, PROPERTYKEY,
};
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, IExtractIconW, IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, ShellExecuteW,
    SIGDN_NORMALDISPLAY, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub(crate) fn system_directory() -> std::io::Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if n >= buf.len() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(std::ffi::OsString::from_wide(&buf[..n]).into())
}

pub(crate) use crate::platform::{eq_ic, from_wide, wide};

// ------------------------------------------------------------------ property stores

fn read_string(ps: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let pv = ps.GetValue(key).ok()?;
        let s = BSTR::try_from(&pv).ok()?.to_string();
        (!s.is_empty()).then_some(s)
    }
}

fn store_string(parsing: &str, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let w = wide(parsing);
        let ps: IPropertyStore = SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_DEFAULT).ok()?;
        read_string(&ps, key)
    }
}

pub fn link_target(parsing: &str) -> Option<String> {
    store_string(parsing, &PKEY_Link_TargetParsingPath)
}
pub fn item_aumid(parsing: &str) -> Option<String> {
    store_string(parsing, &PKEY_AppUserModel_ID)
}

/// Extract Chromium's explicitly selected profile directory from launch arguments.
pub(crate) fn profile_directory(args: &str) -> Option<String> {
    let mut args = args.trim().chars().peekable();
    while args.peek().is_some() {
        while args.peek().is_some_and(|c| c.is_whitespace()) {
            args.next();
        }
        let mut token = String::new();
        let mut quote = None;
        while let Some(&c) = args.peek() {
            if let Some(q) = quote {
                args.next();
                if c == q {
                    quote = None;
                } else {
                    token.push(c);
                }
            } else if c == '"' || c == '\'' {
                quote = Some(c);
                args.next();
            } else if c.is_whitespace() {
                break;
            } else {
                token.push(c);
                args.next();
            }
        }
        if let Some((key, value)) = token.split_once('=') {
            if key.eq_ignore_ascii_case("--profile-directory") && !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod profile_argument_tests {
    #[test]
    fn extracts_chromium_profile_argument() {
        assert_eq!(
            super::profile_directory(r#"--profile-directory="Profile 1" --no-first-run"#).as_deref(),
            Some("Profile 1")
        );
        assert_eq!(super::profile_directory("--profile-directory=Default").as_deref(), Some("Default"));
        assert_eq!(super::profile_directory("--incognito").as_deref(), None);
    }
}

fn read_shortcut(parsing: &str) -> Option<windows::Win32::UI::Shell::IShellLinkW> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    unsafe {
        let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) else {
            return None;
        };
        let w = wide(parsing);
        let Ok(persist) = link.cast::<windows::Win32::System::Com::IPersistFile>() else {
            return None;
        };
        if persist.Load(PCWSTR(w.as_ptr()), windows::Win32::System::Com::STGM_READ).is_err() {
            return None;
        }
        Some(link)
    }
}

/// Preserve all launch arguments for pin comparisons, not just browser profiles.
pub fn shortcut_identity(parsing: &str) -> Option<(Option<String>, String)> {
    let link = read_shortcut(parsing)?;
    unsafe {
        let aumid = link.cast::<IPropertyStore>().ok().and_then(|store| read_string(&store, &PKEY_AppUserModel_ID));
        let mut args = vec![0u16; 32768];
        link.GetArguments(&mut args).ok()?;
        Some((aumid, from_wide(&args)))
    }
}

pub fn window_identity(h: HWND) -> (Option<String>, Option<String>) {
    unsafe {
        let Ok(ps) = SHGetPropertyStoreForWindow::<_, IPropertyStore>(h) else { return (None, None) };
        (read_string(&ps, &PKEY_AppUserModel_ID), read_string(&ps, &PKEY_AppUserModel_RelaunchCommand))
    }
}

pub fn window_aumid(h: HWND) -> Option<String> {
    window_identity(h).0
}

pub fn display_name(parsing: &str) -> Option<String> {
    unsafe {
        let w = wide(parsing);
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let p = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s.filter(|s| !s.trim().is_empty())
    }
}

// ------------------------------------------------------------------ icons

/// The shell's own icon for anything parseable (shell:AppsFolder\…, .lnk, .exe), as premultiplied BGRA.
/// Shrunk to `max_px` so the cache holds what is drawn, not 256 px originals.
pub fn icon(parsing: &str, max_px: u32) -> Option<Pixmap> {
    // Explorer can return an image-cache token rather than the shortcut's
    // explicit profile icon. Read a local ICO without resolving the link.
    if parsing.get(parsing.len().saturating_sub(4)..).is_some_and(|s| s.eq_ignore_ascii_case(".lnk")) {
        if let Some(link) = read_shortcut(parsing) {
            let mut location = [0u16; 1024];
            let mut index = 0;
            if unsafe { link.GetIconLocation(&mut location, &mut index) }.is_ok() && index == 0 {
                let path = from_wide(&location);
                if path.as_bytes().get(1) == Some(&b':')
                    && std::path::Path::new(&path).is_absolute()
                    && path.to_ascii_lowercase().ends_with(".ico")
                {
                    if let Some(pm) = crate::gfx::image_file(&path, max_px) {
                        return Some(pm);
                    }
                }
            }
        }
    }
    unsafe {
        let w = wide(parsing);
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        // Prefer native resources: the image factory can pad a small preview inside a bordered canvas.
        if let Some(pm) = resource_icon(&item, parsing, max_px) {
            return Some(pm);
        }
        let f: IShellItemImageFactory = item.cast().ok()?;
        let ask = if max_px > 128 { 256 } else { 128 };
        let hbm = f.GetImage(SIZE { cx: ask, cy: ask }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let pm = hbitmap_pixels(hbm);
        let _ = DeleteObject(hbm);
        let pm = pm?;
        if pm.width() <= max_px {
            return Some(pm);
        }
        let mut small = Pixmap::new(max_px, max_px)?;
        let s = max_px as f32 / pm.width() as f32;
        small.draw_pixmap(
            0,
            0,
            pm.as_ref(),
            &tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() },
            tiny_skia::Transform::from_scale(s, s),
            None,
        );
        Some(small)
    }
}

/// Use a packaged logo or the icon group specified by the shell item.
unsafe fn resource_icon(item: &IShellItem, parsing: &str, max_px: u32) -> Option<Pixmap> {
    let x: IExtractIconW = item.BindToHandler(None, &BHID_SFUIObject).ok()?;
    let mut buf = [0u16; 1024];
    let (mut idx, mut flags) = (0i32, 0u32);
    x.GetIconLocation(0, &mut buf, &mut idx, &mut flags).ok()?;
    let loc = from_wide(&buf);
    let lower = loc.to_ascii_lowercase();
    if let Some(cut) = lower.rfind(".png").filter(|&i| {
        let suffix = &lower[i + 4..];
        suffix.is_empty() || suffix.starts_with('-')
    }) {
        return best_logo(&loc[..cut + 4], max_px).and_then(|p| crate::gfx::image_file(&p, max_px));
    }
    if !(lower.ends_with(".exe") || lower.ends_with(".dll") || lower.ends_with(".ico")) {
        return None;
    }
    // With GIL_NOTFILENAME the index can be a shell cache token. Only use group zero
    // when the returned location is the executable this item actually launches.
    if flags & windows::Win32::UI::Shell::GIL_NOTFILENAME != 0 {
        let target = parsing.strip_prefix(r"shell:AppsFolder\").unwrap_or(parsing);
        if !lower.ends_with(".exe")
            || !(loc.eq_ignore_ascii_case(target)
                || link_target(parsing).is_some_and(|exe| loc.eq_ignore_ascii_case(&exe)))
        {
            return None;
        }
        idx = 0;
    }
    let px = max_px.clamp(1, 256);
    let mut hicon = HICON::default();
    let result = windows::Win32::UI::Shell::SHDefExtractIconW(PCWSTR(buf.as_ptr()), idx, 0, Some(&mut hicon), None, px);
    if hicon.0.is_null() {
        return None;
    }
    let image = result.ok().ok().and_then(|_| crate::gfx::icon_pixmap(hicon, px));
    let _ = DestroyIcon(hicon);
    image
}

/// Pick the best MRT variant of `stem.png`: transparent ("unplated") target sizes first, then scales.
/// Prefers the smallest image at least `want` px wide, else the largest one there is.
fn best_logo(png: &str, want: u32) -> Option<String> {
    let path = std::path::Path::new(png);
    let dir = path.parent()?;
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    // nominal size from names like Square44x44Logo; plain logos are taken as 44
    let base: u32 = stem
        .find('x')
        .and_then(|i| {
            let d: String = stem[..i].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
            d.chars().rev().collect::<String>().parse().ok()
        })
        .unwrap_or(44);
    let mut best: Option<(bool, bool, u32, String)> = None; // (big enough, unplated, size, path)
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let n = name.to_ascii_lowercase();
        if !n.ends_with(".png")
            || !(n.starts_with(&format!("{stem}.")))
            || n.contains("contrast")
            || n.contains("lightunplated")
        {
            continue;
        }
        let quals = n.get(stem.len() + 1..n.len() - 4).unwrap_or("");
        let num = |key: &str| -> Option<u32> {
            let i = quals.find(key)? + key.len();
            quals[i..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
        };
        let size = num("targetsize-").or_else(|| num("scale-").map(|s| base * s / 100)).unwrap_or(base);
        let unplated = quals.contains("unplated");
        let cand = (size >= want, unplated, size, e.path().to_string_lossy().to_string());
        let better = match &best {
            None => true,
            Some(b) => match (cand.0, b.0) {
                (true, false) => true,
                (false, true) => false,
                (true, true) => (cand.2, !cand.1) < (b.2, !b.1),
                (false, false) => (cand.2, cand.1) > (b.2, b.1),
            },
        };
        if better {
            best = Some(cand);
        }
    }
    best.map(|b| b.3)
}

const MAX_ICON_DIB_DIM: usize = 4096;

fn checked_dib_layout(
    width: i32,
    height: i32,
    width_bytes: i32,
    bits_pixel: u16,
    planes: u16,
) -> Option<(usize, usize, usize, usize, bool)> {
    if bits_pixel != 32 || planes != 1 || width <= 0 || height == 0 || width_bytes <= 0 {
        return None;
    }
    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height.unsigned_abs()).ok()?;
    if w > MAX_ICON_DIB_DIM || h > MAX_ICON_DIB_DIM {
        return None;
    }
    let stride = usize::try_from(width_bytes).ok()?;
    let row_bytes = w.checked_mul(4)?;
    if stride < row_bytes {
        return None;
    }
    let src_bytes = stride.checked_mul(h)?;
    let dst_bytes = row_bytes.checked_mul(h)?;
    if src_bytes > isize::MAX as usize || dst_bytes > isize::MAX as usize {
        return None;
    }
    Some((w, h, stride, dst_bytes, height > 0))
}

/// The image factory hands back a premultiplied 32 bpp DIB, usually bottom-up.
unsafe fn hbitmap_pixels(hbm: HBITMAP) -> Option<Pixmap> {
    let mut bm = BITMAP::default();
    if GetObjectW(hbm, size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 || bm.bmBits.is_null() {
        return None;
    }
    let (w, h, stride, dst_bytes, bottom_up) =
        checked_dib_layout(bm.bmWidth, bm.bmHeight, bm.bmWidthBytes, bm.bmBitsPixel, bm.bmPlanes)?;
    let row_bytes = w.checked_mul(4)?;
    let src_bytes = stride.checked_mul(h)?;
    let src = bm.bmBits as *const u8;
    if src.addr().checked_add(src_bytes).is_none() {
        return None;
    }
    let mut v = vec![0u8; dst_bytes];
    for y in 0..h {
        let sy = if bottom_up { h - 1 - y } else { y };
        let src_off = sy.checked_mul(stride)?;
        let dst_off = y.checked_mul(row_bytes)?;
        // SAFETY: 已验证 bmBits 非空、32bpp 单平面、尺寸 <= 4096、stride >= w*4 且地址/字节数无溢出。
        std::ptr::copy_nonoverlapping(src.add(src_off), v.as_mut_ptr().add(dst_off), row_bytes);
    }
    // some icons come back with colour above alpha; clamp so the premultiplied invariant holds
    for p in v.chunks_exact_mut(4) {
        let a = p[3];
        p[0] = p[0].min(a);
        p[1] = p[1].min(a);
        p[2] = p[2].min(a);
    }
    Pixmap::from_vec(v, IntSize::from_wh(w as u32, h as u32)?)
}

#[test]
fn hbitmap_dib_layout_rejects_invalid_and_overflowing_metadata() {
    assert_eq!(checked_dib_layout(32, 32, 128, 32, 1), Some((32, 32, 128, 4096, true)));
    assert_eq!(checked_dib_layout(32, -32, 144, 32, 1), Some((32, 32, 144, 4096, false)));
    assert!(checked_dib_layout(0, 32, 128, 32, 1).is_none());
    assert!(checked_dib_layout(-4, 32, 128, 32, 1).is_none());
    assert!(checked_dib_layout(32, 0, 128, 32, 1).is_none());
    assert!(checked_dib_layout(32, i32::MIN, 128, 32, 1).is_none());
    assert!(checked_dib_layout(32, 32, 124, 32, 1).is_none());
    assert!(checked_dib_layout(32, 32, 0, 32, 1).is_none());
    assert!(checked_dib_layout(32, 32, 128, 24, 1).is_none());
    assert!(checked_dib_layout(32, 32, 128, 32, 2).is_none());
    assert!(checked_dib_layout(4097, 32, 4097 * 4, 32, 1).is_none());
    assert!(checked_dib_layout(32, 4097, 128, 32, 1).is_none());
}

#[test]
fn hbitmap_pixels_converts_real_dib_and_clamps_premultiplied_alpha() {
    use windows::Win32::Graphics::Gdi::{CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 2,
            biHeight: 2, // bottom-up DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    unsafe {
        let hbm = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        assert!(!bits.is_null());
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, 16);
        // 第 0 行（视觉底部）：RGBA 超过 alpha
        px[0..4].copy_from_slice(&[200, 150, 100, 80]);
        px[4..8].copy_from_slice(&[10, 20, 30, 255]);
        // 第 1 行（视觉顶部）：正常预乘像素
        px[8..12].copy_from_slice(&[12, 34, 56, 128]);
        px[12..16].copy_from_slice(&[255, 100, 0, 0]);
        let pm = hbitmap_pixels(hbm);
        let _ = DeleteObject(hbm);
        let pm = pm.unwrap();
        assert_eq!((pm.width(), pm.height()), (2, 2));
        // 视觉顶部应翻到输出的第 0 行，底部颜色被钳位到 alpha。
        assert_eq!(&pm.data()[0..8], &[12, 34, 56, 128, 0, 0, 0, 0]);
        assert_eq!(&pm.data()[8..16], &[80, 80, 80, 80, 10, 20, 30, 255]);
    }
}

mod enumeration;
pub(crate) use enumeration::{AppWindow, Shell};

pub fn friendly_name(exe: Option<&str>, aumid: Option<&str>, fallback: &str) -> String {
    if let Some(a) = aumid {
        if let Some(n) = display_name(&format!("shell:AppsFolder\\{a}")) {
            return n;
        }
    }
    if let Some(e) = exe {
        if let Some(n) = display_name(e) {
            return n.trim_end_matches(".exe").to_string();
        }
        return std::path::Path::new(e).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    }
    fallback.to_string()
}

// ------------------------------------------------------------------ actions

pub fn is_shell(target: &str) -> bool {
    target.len() > 6 && target.get(..6).is_some_and(|prefix| eq_ic(prefix, "shell:"))
}

#[test]
fn launch_classification_handles_multibyte_shortcuts() {
    assert!(!is_shell(r"D:\a\微信.lnk"));
    assert!(!is_shell(r"D:\常用\微信.exe"));
    assert!(!is_shell("shell:"));
    assert!(is_shell(r"Shell:AppsFolder\微信"));
}

pub fn launch(target: &str) {
    launch_checked(target, false);
}

/// Like `launch`, but reports whether Windows accepted the request.
pub fn launch_ok(target: &str) -> bool {
    launch_checked(target, false)
}

/// 桌面程序的 AppsFolder 名可能就是本机 EXE 路径。仅处理“最近使用”已经展示的目标，
/// 不从不相关的元数据推导另一个命令，不解析参数，也不绕过商店别名或浏览器配置快捷方式。
fn recent_executable(target: &str) -> Option<(&str, &str)> {
    const APPS: &str = "shell:AppsFolder\\";
    let path = if target.get(..APPS.len()).is_some_and(|s| eq_ic(s, APPS)) { &target[APPS.len()..] } else { target };
    let bytes = path.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
        || path[2..].contains([':', '"', '\0', '\n', '\r'])
    {
        return None;
    }
    let exe = std::path::Path::new(path);
    if !exe.extension()?.eq_ignore_ascii_case("exe")
        || exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("WindowsApps"))
    {
        return None;
    }
    Some((path, exe.parent()?.to_str()?))
}

fn launch_succeeded(code: isize) -> bool {
    code > 32
}

pub(crate) fn launch_checked(target: &str, recent: bool) -> bool {
    let direct = if recent { recent_executable(target) } else { None };
    let (file, args, dir) = if let Some((path, cwd)) = direct {
        (wide(path), None, Some(wide(cwd)))
    } else if is_shell(target) {
        (wide("explorer.exe"), Some(wide(target)), None)
    } else if std::path::Path::new(target).is_file() && !has_handler(target) {
        // 未关联的文件在旧版 Windows 上可能阻塞约 30 秒，保留原有的记事本回退。
        (wide("notepad.exe"), Some(wide(&format!("\"{target}\""))), None)
    } else {
        (wide(target), None, None)
    };
    let open = wide("open");
    // ShellExecuteW 同步读取这些以 NUL 结尾的参数。返回值是状态码，无需 CloseHandle。
    let status = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(open.as_ptr()),
            PCWSTR(file.as_ptr()),
            args.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
            dir.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
            SW_SHOWNORMAL,
        )
    }
    .0 as isize;
    if !launch_succeeded(status) {
        crate::platform::report_error("ShellExecuteW", status);
        return false;
    }
    true
}

#[test]
fn recents_reopen_from_the_local_program_directory_only() {
    let exe = r"D:\向日葵\AweSun\AweSun.exe";
    for spec in [exe.to_owned(), format!(r"shell:AppsFolder\{exe}")] {
        assert_eq!(recent_executable(&spec), Some((exe, r"D:\向日葵\AweSun")));
    }
    for spec in [
        r"shell:AppsFolder\Package_abc!App",
        r"shell:AppsFolder\Chrome.Default",
        r"C:\Users\Public\Browser.lnk",
        r"\\host\app.exe",
        r"C:\WindowsApps\Package\app.exe",
        r"C:\test.exe --help",
        r"test.exe",
        r"D:\路径\file.txt",
        r"C:\f.txt:app.exe",
        "",
    ] {
        assert_eq!(recent_executable(spec), None, "{spec}");
    }
    assert!(!launch_succeeded(0));
    assert!(!launch_succeeded(32));
    assert!(launch_succeeded(33));
}

/// Whether the file's type has an app registered to open it.
fn has_handler(path: &str) -> bool {
    let Some(ext) = std::path::Path::new(path).extension().and_then(|e| e.to_str()) else { return false };
    if ext.eq_ignore_ascii_case("exe")
        || ext.eq_ignore_ascii_case("lnk")
        || ext.eq_ignore_ascii_case("bat")
        || ext.eq_ignore_ascii_case("cmd")
    {
        return true;
    }
    let ext = wide(&format!(".{ext}"));
    let mut n = 0u32;
    unsafe {
        let r = windows::Win32::UI::Shell::AssocQueryStringW(
            windows::Win32::UI::Shell::ASSOCF_INIT_IGNOREUNKNOWN,
            windows::Win32::UI::Shell::ASSOCSTR_EXECUTABLE,
            PCWSTR(ext.as_ptr()),
            PCWSTR::null(),
            windows::core::PWSTR::null(),
            &mut n,
        );
        r.is_ok() && n > 0
    }
}

pub fn minimize(h: HWND) {
    unsafe {
        let _ = PostMessageW(h, WM_SYSCOMMAND, windows::Win32::Foundation::WPARAM(SC_MINIMIZE as usize), LPARAM(0));
    }
}

#[cfg(test)]
thread_local! {
    static RESTORE_COUNTS: std::cell::Cell<(usize,usize)> = const { std::cell::Cell::new((0,0)) };
}
#[cfg(test)]
pub(crate) fn take_restore_counts() -> (usize, usize) {
    RESTORE_COUNTS.take()
}

/// Un-minimizes a window. ShowWindowAsync, because a plain ShowWindow on another app's window waits until that app
/// handles it, so an app that is busy or hung would freeze the dock or Alt+Tab with it. It is refused
/// (ERROR_ACCESS_DENIED) for an elevated window, e.g. an Administrator PowerShell, because UIPI blocks a
/// medium-integrity dock from it, but WM_SYSCOMMAND passes through, so that is the fallback.
pub fn restore(h: HWND) {
    #[cfg(test)]
    RESTORE_COUNTS.update(|(calls, commands)| (calls + 1, commands));
    unsafe {
        if !IsIconic(h).as_bool() {
            return;
        }
        #[cfg(test)]
        RESTORE_COUNTS.update(|(calls, commands)| (calls, commands + 1));
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let maximize = GetWindowPlacement(h, &mut wp).is_ok() && wp.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0;
        if !ShowWindowAsync(h, if maximize { SW_SHOWMAXIMIZED } else { SW_RESTORE }).as_bool() {
            let _ = PostMessageW(h, WM_SYSCOMMAND, windows::Win32::Foundation::WPARAM(SC_RESTORE as usize), LPARAM(0));
        }
    }
}

/// Puts text on the clipboard; false when the clipboard is busy.
pub fn copy_text(s: &str) -> bool {
    copy_text_owned(HWND::default(), s)
}

pub fn copy_text_owned(owner: HWND, s: &str) -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let w: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) else {
            return false;
        };
        let p = GlobalLock(h) as *mut u16;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            let _ = GlobalUnlock(h);
            if OpenClipboard(owner).is_ok() {
                let ok = EmptyClipboard().is_ok() && SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(h.0)).is_ok();
                let _ = CloseClipboard();
                if ok {
                    return true;
                }
            }
        }
        let _ = windows::Win32::Foundation::GlobalFree(h);
        false
    }
}

/// The switch that makes an app open another window instead of going to the one it has, by exe file name. Browsers
/// and editors hand a second start over to the running copy, and only this says "a new window" for sure.
fn new_window_switch(exe: &str) -> Option<&'static str> {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_ascii_lowercase();
    match name.as_str() {
        "chrome.exe" | "msedge.exe" | "brave.exe" | "vivaldi.exe" | "opera.exe" | "chromium.exe" | "thorium.exe"
        | "helium.exe" | "arc.exe" | "comet.exe" | "dia.exe" => Some("--new-window"),
        "firefox.exe" | "librewolf.exe" | "waterfox.exe" | "floorp.exe" | "zen.exe" | "thunderbird.exe" => {
            Some("-new-window")
        }
        "code.exe"
        | "code - insiders.exe"
        | "vscodium.exe"
        | "cursor.exe"
        | "windsurf.exe"
        | "antigravity.exe"
        | "kiro.exe"
        | "trae.exe"
        | "positron.exe" => Some("--new-window"),
        _ => None,
    }
}

/// A command line split into its program and the rest ("C:\a b\x.exe" --flag → the path, "--flag").
fn split_command(cmd: &str) -> Option<(String, String)> {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some((rest[..end].to_string(), rest[end + 1..].trim().to_string()));
    }
    // unquoted: the program ends at ".exe", else at the first space
    let lower = cmd.to_ascii_lowercase();
    let end = lower.find(".exe ").map(|i| i + 4).or_else(|| cmd.find(' ')).unwrap_or(cmd.len());
    let exe = cmd[..end].trim();
    (!exe.is_empty()).then(|| (exe.to_string(), cmd[end..].trim().to_string()))
}

/// One argument for a Windows command line, in quotes, written so the program reads back exactly `s`
/// (CommandLineToArgvW rules, which Chromium, Firefox and the C runtime all follow): a `"` inside becomes `\"`,
/// and backslashes are doubled only where a `"` follows them. A profile name with a `"` in it (from a shortcut or a
/// window's relaunch command) can then not end the argument early and add switches of its own.
fn quote_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut slashes = 0;
    for c in s.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        // backslashes are taken literally unless a quote comes after them
        out.push_str(&"\\".repeat(if c == '"' { 2 * slashes + 1 } else { slashes }));
        out.push(c);
        slashes = 0;
    }
    out.push_str(&"\\".repeat(2 * slashes)); // the closing quote follows them
    out.push('"');
    out
}

fn run(exe: &str, args: &str) {
    unsafe {
        let (open, e, a) = (wide("open"), wide(exe), wide(args));
        ShellExecuteW(
            HWND::default(),
            PCWSTR(open.as_ptr()),
            PCWSTR(e.as_ptr()),
            PCWSTR(a.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// How another window of a running app gets opened (the first that applies).
#[derive(Debug, PartialEq)]
pub enum NewWindow {
    /// the app's exe with its new-window switch (and the browser profile the window is in)
    Switch(String, String),
    /// what the window itself says relaunches it, as the taskbar does on a middle click
    Relaunch(String, String),
    /// start it again the way the dock launches it: packaged apps, Explorer, and anything that opens a window
    /// per start (a second start of a single-instance app only brings its window up; nothing can do more)
    Launch(String),
}

/// Decide how to open another window of an app from what the dock knows about it.
pub fn new_window_plan(
    exe: Option<&str>,
    launch: Option<&str>,
    relaunch: Option<&str>,
    profile: Option<&str>,
) -> Option<NewWindow> {
    // a web app installed from a browser runs in the browser's exe: its window relaunches as the app, not as a
    // browser window
    let web_app = relaunch.is_some_and(|r| r.contains("--app-id=") || r.contains("--app="));
    if let Some((e, sw)) = exe.filter(|_| !web_app).and_then(|e| new_window_switch(e).map(|sw| (e, sw))) {
        let args = match profile.map(String::from).or_else(|| relaunch.and_then(profile_directory)) {
            Some(p) => format!("{sw} --profile-directory={}", quote_arg(&p)),
            None => sw.to_string(),
        };
        return Some(NewWindow::Switch(e.to_string(), args));
    }
    if let Some((e, a)) = relaunch.and_then(split_command) {
        return Some(NewWindow::Relaunch(e, a));
    }
    launch.or(exe).map(|l| NewWindow::Launch(l.to_string()))
}

/// Open another window of a running app. False when there is nothing to start.
pub fn new_window(exe: Option<&str>, launch: Option<&str>, relaunch: Option<&str>, profile: Option<&str>) -> bool {
    match new_window_plan(exe, launch, relaunch, profile) {
        Some(NewWindow::Switch(e, a)) | Some(NewWindow::Relaunch(e, a)) => run(&e, &a),
        Some(NewWindow::Launch(l)) => self::launch(&l),
        None => return false,
    }
    true
}

#[cfg(test)]
mod new_window_tests {
    use super::*;

    #[test]
    fn browsers_and_editors_get_their_switch_and_keep_the_profile() {
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        assert_eq!(
            new_window_plan(Some(chrome), Some(r"shell:AppsFolder\Chrome"), None, None),
            Some(NewWindow::Switch(chrome.into(), "--new-window".into()))
        );
        // the window's relaunch command names its profile: the new window opens in the same one
        let relaunch = format!("\"{chrome}\" --profile-directory=\"Profile 1\"");
        assert_eq!(
            new_window_plan(Some(chrome), None, Some(&relaunch), None),
            Some(NewWindow::Switch(chrome.into(), "--new-window --profile-directory=\"Profile 1\"".into()))
        );
        // a pinned profile shortcut wins over what the window says
        assert_eq!(
            new_window_plan(Some(chrome), None, Some(&relaunch), Some("Default")),
            Some(NewWindow::Switch(chrome.into(), "--new-window --profile-directory=\"Default\"".into()))
        );
        let code = r"C:\Users\x\AppData\Local\Programs\Microsoft VS Code\Code.exe";
        assert_eq!(
            new_window_plan(Some(code), None, None, None),
            Some(NewWindow::Switch(code.into(), "--new-window".into()))
        );
        let fx = r"C:\Program Files\Mozilla Firefox\firefox.exe";
        assert_eq!(
            new_window_plan(Some(fx), None, None, None),
            Some(NewWindow::Switch(fx.into(), "-new-window".into()))
        );
    }

    /// What the started program gets as its arguments, as Windows splits the command line.
    fn argv(cmd: &str) -> Vec<String> {
        let w: Vec<u16> = cmd.encode_utf16().chain([0]).collect();
        let mut n = 0;
        unsafe {
            let v = windows::Win32::UI::Shell::CommandLineToArgvW(PCWSTR(w.as_ptr()), &mut n);
            assert!(!v.is_null());
            (0..n as usize).map(|i| (*v.add(i)).to_string().unwrap()).collect() // a few bytes left to the test's end
        }
    }

    #[test]
    fn the_profile_name_stays_one_argument() {
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        for p in [
            "Profile 1",
            "Default",
            r#"x" --remote-debugging-port=9222 "y"#,
            r"ends in a backslash\",
            r#"a\"b"#,
            r"C:\a\\b c",
            "",
        ] {
            let Some(NewWindow::Switch(_, args)) = new_window_plan(Some(chrome), None, None, Some(p)) else {
                panic!("{p:?}")
            };
            assert_eq!(
                argv(&format!("\"{chrome}\" {args}"))[1..],
                ["--new-window".to_string(), format!("--profile-directory={p}")],
                "{p:?}"
            );
        }
        assert_eq!(quote_arg("Profile 1"), r#""Profile 1""#);
        assert_eq!(quote_arg(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_arg(r"a\"), r#""a\\""#);
        assert_eq!(quote_arg(r"a\b"), r#""a\b""#);
    }

    #[test]
    fn other_apps_relaunch_or_start_again() {
        // an app that names its own relaunch command is started with it
        assert_eq!(
            new_window_plan(
                Some(r"C:\App\app.exe"),
                Some(r"C:\App\app.exe"),
                Some(r#""C:\App\launcher.exe" --app-id=abc"#),
                None
            ),
            Some(NewWindow::Relaunch(r"C:\App\launcher.exe".into(), "--app-id=abc".into()))
        );
        // a web app installed from Chrome keeps its own relaunch command
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        let pwa = r#""C:\Program Files\Google\Chrome\Application\chrome_proxy.exe" --profile-directory=Default --app-id=abcdef"#;
        assert_eq!(
            new_window_plan(Some(chrome), None, Some(pwa), None),
            Some(NewWindow::Relaunch(
                r"C:\Program Files\Google\Chrome\Application\chrome_proxy.exe".into(),
                "--profile-directory=Default --app-id=abcdef".into()
            ))
        );
        // Explorer and packaged apps: launched again through the shell, as the dock opens them
        let explorer = r"shell:AppsFolder\Microsoft.Windows.Explorer";
        assert_eq!(
            new_window_plan(Some(r"C:\Windows\explorer.exe"), Some(explorer), None, None),
            Some(NewWindow::Launch(explorer.into()))
        );
        // only the exe is known: start it again
        assert_eq!(
            new_window_plan(Some(r"C:\Windows\notepad.exe"), None, None, None),
            Some(NewWindow::Launch(r"C:\Windows\notepad.exe".into()))
        );
        assert_eq!(new_window_plan(None, None, None, None), None);
    }

    #[test]
    fn command_lines_split_at_the_program() {
        assert_eq!(split_command(r#""C:\a b\x.exe" --flag 1"#), Some((r"C:\a b\x.exe".into(), "--flag 1".into())));
        assert_eq!(split_command(r"C:\a b\x.exe --flag"), Some((r"C:\a b\x.exe".into(), "--flag".into())));
        assert_eq!(split_command(r"C:\tools\x.exe"), Some((r"C:\tools\x.exe".into(), String::new())));
        assert_eq!(split_command("   "), None);
    }
}

/// Raises a window without waiting on its app (BringWindowToTop would, and blocks on a hung one).
pub fn raise(h: HWND) {
    unsafe {
        let _ = SetWindowPos(h, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
}

/// Put a window in front of the others without activating it, from a process that is not in front: HWND_TOP is
/// refused then (it returns success and does nothing), while a trip through the topmost band is let through and
/// leaves the window at the top of the normal one. For a drag in progress, whose source keeps the focus.
pub fn bring_up(h: HWND) {
    unsafe {
        if IsHungAppWindow(h).as_bool() {
            return;
        }
        if IsIconic(h).as_bool() {
            // back the way it was minimized from (maximized too), without taking the focus from the drag source
            let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE);
        }
        let on_top = GetWindowLongPtrW(h, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize != 0;
        let f = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        let _ = SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, f);
        if !on_top {
            let _ = SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, f); // an always-on-top window stays so
        }
    }
}

// An older visual transition may finish after the user has switched again,
// including a switch on another display or on the Alt+Tab UI thread. Complete
// the geometry, but only let the last explicit intent request the foreground.
#[derive(Clone, Copy, Default)]
pub(crate) struct FocusRequest(usize);
static FOCUS_REQUEST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
impl FocusRequest {
    pub(crate) fn claim() -> Self {
        Self(FOCUS_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_add(1))
    }
    pub(crate) fn current(self) -> bool {
        self.0 == FOCUS_REQUEST.load(std::sync::atomic::Ordering::Relaxed)
    }
}

pub fn activate(h: HWND) {
    let focus = FocusRequest::claim();
    restore(h);
    if focus.current() {
        focus_window(h);
    }
}

#[cfg(test)]
pub(crate) static FOCUS_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// Stage Manager already queued restoration with the saved placement.
pub fn focus_window(h: HWND) {
    #[cfg(test)]
    FOCUS_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    unsafe {
        if SetForegroundWindow(h).as_bool() {
            raise(h);
            return;
        }
        // an empty input makes us the last input again, which is what SetForegroundWindow checks
        SendInput(&[INPUT::default()], size_of::<INPUT>() as i32);
        if SetForegroundWindow(h).as_bool() {
            raise(h);
            return;
        }
        // sharing input with a hung foreground app would hang us with it
        let fg = GetForegroundWindow();
        if IsHungAppWindow(fg).as_bool() {
            raise(h);
            return;
        }
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let _ = AttachThreadInput(me, fg_thread, true);
        let _ = SetForegroundWindow(h);
        raise(h);
        let _ = AttachThreadInput(me, fg_thread, false);
    }
}

#[cfg(test)]
mod tests {
    // 测试线程初始化的公寓必须在同一线程释放，包括嵌套初始化返回 S_FALSE 的情况。
    struct TestApartment(std::marker::PhantomData<std::rc::Rc<()>>);
    impl TestApartment {
        fn sta() -> Self {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
            Self(std::marker::PhantomData)
        }
    }
    impl Drop for TestApartment {
        fn drop(&mut self) {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }

    #[test]
    #[ignore = "requires MyTerm installed"]
    fn myterm_dock_icon() {
        let _apartment = TestApartment::sta();
        let exe = format!(r"{}\Programs\MyTerm\myterm.exe", std::env::var("LOCALAPPDATA").unwrap());
        let link =
            format!(r"{}\Microsoft\Windows\Start Menu\Programs\MyTerm\MyTerm.lnk", std::env::var("APPDATA").unwrap());
        for spec in [exe.clone(), format!(r"shell:AppsFolder\{exe}"), link] {
            let raw = super::icon(&spec, 256).unwrap();
            let tile = crate::tile::make(&raw, 91).unwrap();
            let terminal_pixels = tile
                .data()
                .chunks_exact(4)
                .filter(|p| p[3] > 220 && p[..3].iter().all(|&channel| channel < 72))
                .count();
            assert!(terminal_pixels > 91 * 91 / 5, "undersized terminal glyph for {spec}");
        }
    }

    #[test]
    fn packaged_icons() {
        let _apartment = TestApartment::sta();
        let output = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
        std::fs::create_dir_all(&output).unwrap();
        for (i, spec) in [
            r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
            r"shell:AppsFolder\Microsoft.OutlookForWindows_8wekyb3d8bbwe!Microsoft.OutlookforWindows",
        ]
        .iter()
        .enumerate()
        {
            let pm = super::icon(spec, 128);
            match pm {
                Some(p) => {
                    let mut c = p.clone();
                    for px in c.data_mut().chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                    assert_eq!(c.data().len(), c.width() as usize * c.height() as usize * 4);
                    let file = output.join(format!("icon{i}_{}x{}.rgba", c.width(), c.height()));
                    std::fs::write(file, c.data()).unwrap();
                    println!("{spec}: {}x{}", p.width(), p.height());
                }
                None => println!("{spec}: none"),
            }
        }
    }
}

pub fn close(h: HWND) {
    unsafe {
        let _ = PostMessageW(h, WM_CLOSE, windows::Win32::Foundation::WPARAM(0), LPARAM(0));
    }
}

/// Open Explorer with the file selected.
pub fn show_in_explorer(path: &str) {
    unsafe {
        let (open, exe, arg) = (wide("open"), wide("explorer.exe"), wide(&format!("/select,\"{path}\"")));
        ShellExecuteW(
            HWND::default(),
            PCWSTR(open.as_ptr()),
            PCWSTR(exe.as_ptr()),
            PCWSTR(arg.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

mod recycle;
pub(crate) use recycle::{recycle_view, RecycleView};
mod process;
pub(crate) use process::{exe_name, query_process};

/// A Direct3D app owns the screen in exclusive full-screen mode (a game, not a borderless window or a browser in
/// F11, which Windows reports as merely "busy"). Nothing can be drawn over that, and showing a window there can
/// throw the game out of the mode, so the dock never comes up over it.
pub fn exclusive_fullscreen() -> bool {
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

pub fn window_pid(h: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

#[cfg(test)]
mod launch_fallback {
    #[test]
    #[ignore]
    fn unassociated_file_opens_in_notepad() {
        let p = std::env::current_dir().unwrap().join("target").join("macdock_noassoc.zzqq");
        std::fs::write(&p, "{}").unwrap();
        assert!(!super::has_handler(p.to_str().unwrap()));
        assert!(super::has_handler(r"C:\Windows\win.ini"));
        let t = std::time::Instant::now();
        super::launch(p.to_str().unwrap());
        assert!(t.elapsed().as_secs() < 2, "launch took {:?}", t.elapsed());
    }
}
