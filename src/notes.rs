//! Single main-thread editor. No borrowed state survives a Win32 call.
use crate::{i18n::t, shell::wide, widget_data};
use std::{
    cell::{Cell, RefCell},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::EM_SETLIMITTEXT,
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL},
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};
thread_local! {
    static HOST:Cell<HWND>=Cell::new(HWND::default());
    static EDIT:Cell<HWND>=Cell::new(HWND::default());
    static FONT:Cell<HFONT>=Cell::new(HFONT::default());
    static BASE:RefCell<Option<String>>=const{RefCell::new(None)};
    static DIRTY:Cell<bool>=const{Cell::new(false)};
    static IME:Cell<bool>=const{Cell::new(false)};
}
fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) if s.contains('\0') => Err(io::ErrorKind::InvalidData.into()),
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn encode(base: &str, edit: &str) -> String {
    let mut s = edit.replace("\r\n", "\n");
    if base.contains("\r\n") || !base.contains('\n') {
        s = s.replace('\n', "\r\n");
    }
    if base.starts_with('\u{feff}') {
        s.insert(0, '\u{feff}');
    }
    s
}
fn write_new(path: &Path, s: &str) -> io::Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(s.as_bytes())?;
    f.sync_all()
}
fn commit(path: &Path, base: Option<&str>, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    if let Err(e)=write_new(&tmp,text){
        if e.kind()!=io::ErrorKind::AlreadyExists {let _=fs::remove_file(&tmp);}
        return Err(e);
    }
    let result = (|| {
        if read(path)?.as_deref() != base {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if base.is_some() {
            fs::rename(&tmp, path)
        } else {
            // On Windows rename without REPLACE_EXISTING also works on FAT/exFAT.
            use std::os::windows::ffi::OsStrExt;
            #[link(name="kernel32")]
            extern "system" { fn MoveFileW(from:*const u16,to:*const u16)->i32; }
            let from:Vec<u16>=tmp.as_os_str().encode_wide().chain([0]).collect();
            let to:Vec<u16>=path.as_os_str().encode_wide().chain([0]).collect();
            if unsafe{MoveFileW(from.as_ptr(),to.as_ptr())}==0 {Err(io::Error::last_os_error())}else{Ok(())}
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
fn caption(h: HWND, label: &str) {
    unsafe {
        let _ = SetWindowTextW(h, PCWSTR(wide(t(label)).as_ptr()));
    }
}
fn editor_text() -> Option<String> {
    let edit = EDIT.get();
    if edit.is_invalid() || IME.get() { return None; }
    unsafe {
        let len = GetWindowTextLengthW(edit);
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(edit, &mut buf);
        if n != len { return None; }
        String::from_utf16(&buf[..n as usize]).ok()
    }
}

fn message(text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe {
        MessageBoxW(HWND::default(), PCWSTR(wide(t(text)).as_ptr()),
            PCWSTR(wide(t("Notes")).as_ptr()), flags | MB_TOPMOST)
    }
}

fn copy_source() -> Option<String> {
    if IME.get() { return None; }
    if DIRTY.get() { return editor_text(); }
    let raw = read(&note_path()).ok()?.unwrap_or_default();
    Some(raw.trim_start_matches('\u{feff}').to_owned())
}

pub fn copy_all(owner: HWND) {
    match copy_source() {
        Some(s) if s.is_empty() => { message("The note is already empty.", MB_OK); }
        Some(s) if crate::shell::copy_text_owned(owner, &s) => {}
        _ => { message("Could not copy the note. Try again.", MB_OK | MB_ICONWARNING); }
    }
}

fn clear_with(confirm: impl FnOnce() -> bool) -> io::Result<()> {
    let h = HOST.get();
    let path = note_path();
    let original = read(&path)?;
    let check = || io::Error::from(io::ErrorKind::WouldBlock);
    let draft = || if h.is_invalid() { Ok(None) } else { editor_text().map(Some).ok_or_else(check) };
    let before = draft()?;
    if original.as_deref().unwrap_or("").is_empty() && before.as_deref().unwrap_or("").is_empty() {
        return Ok(());
    }
    // Pause autosave while the confirmation pumps window messages.
    if !h.is_invalid() { unsafe { let _ = KillTimer(h, 1); } }
    let accepted = confirm();
    schedule();
    if !accepted { return Ok(()); }
    // The modal dialog pumps messages. Do not erase a changed draft or a newer disk revision.
    if HOST.get() != h || draft()? != before ||
        (!h.is_invalid() && BASE.with_borrow(|v| *v != original)) {
        return Err(check());
    }
    commit(&path, original.as_deref(), "")?;
    if !h.is_invalid() {
        unsafe {
            SetWindowTextW(EDIT.get(), w!("")).map_err(|_| check())?;
            let _ = KillTimer(h, 1);
        }
        BASE.set(Some(String::new()));
        DIRTY.set(false);
        caption(h, "Notes");
    }
    widget_data::notes_saved();
    Ok(())
}

pub fn clear() {
    if clear_with(|| message("Clear all text from every Notes widget? The widgets will stay on your desktop.",
        MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES).is_err() {
        message("Could not clear the note. Check the file or editor for changes.", MB_OK | MB_ICONWARNING);
    }
}

fn save(exiting: bool) -> bool {
    if !DIRTY.get() {
        return true;
    }
    if IME.get() {
        return false;
    }
    let h = HOST.get();
    let path = note_path();
    let Some(text) = editor_text() else { return false; };
    let original = BASE.with_borrow(|s| s.clone());
    let data = encode(original.as_deref().unwrap_or(""), &text);
    if commit(&path, original.as_deref(), &data).is_err() {
        if exiting {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            if write_new(
                &path.with_file_name(format!("notes-draft-{stamp}.txt")),
                &data,
            )
            .is_ok()
            {
                return true;
            }
        }
        caption(h, "Not saved. Check notes.txt or copy your draft.");
        return false;
    }
    BASE.set(Some(data));
    DIRTY.set(false);
    caption(h, "Notes");
    widget_data::notes_saved();
    true
}
fn schedule() {
    if DIRTY.get() && !IME.get() {
        unsafe {
            SetTimer(HOST.get(), 1, 600, None);
        }
    }
}
unsafe extern "system" fn input(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    match m {
        WM_IME_STARTCOMPOSITION => {
            IME.set(true);
            let _ = KillTimer(HOST.get(), 1);
        }
        WM_IME_ENDCOMPOSITION => {
            let r = DefSubclassProc(h, m, w, l);
            IME.set(false);
            schedule();
            return r;
        }
        WM_KEYDOWN if w.0 == 0x53 && GetKeyState(VK_CONTROL.0 as i32) < 0 => {
            save(false);
            return LRESULT(0);
        }
        WM_CHAR if w.0 == 19 => return LRESULT(0),
        _ => {}
    }
    DefSubclassProc(h, m, w, l)
}
unsafe fn layout(h: HWND) {
    let edit = EDIT.get();
    if edit.is_invalid() {
        return;
    }
    let mut r = RECT::default();
    let _ = GetClientRect(h, &mut r);
    let pad = (GetDpiForWindow(h) as i32 / 6).max(8);
    let _ = MoveWindow(
        edit,
        pad,
        pad,
        (r.right - 2 * pad).max(1),
        (r.bottom - 2 * pad).max(1),
        true,
    );
}
unsafe fn font(h: HWND) {
    let mut lf = LOGFONTW::default();
    lf.lfHeight = -(GetDpiForWindow(h) as i32 / 6);
    let name = wide("Segoe UI");
    lf.lfFaceName[..name.len()].copy_from_slice(&name);
    let f = CreateFontIndirectW(&lf);
    if !f.is_invalid() {
        SendMessageW(EDIT.get(), WM_SETFONT, WPARAM(f.0 as usize), LPARAM(1));
        let old = FONT.replace(f);
        if !old.is_invalid() {
            let _ = DeleteObject(old);
        }
    }
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_COMMAND
            if (w.0 >> 16) as u32 == EN_CHANGE && l.0 != 0 && l.0 == EDIT.get().0 as isize =>
        {
            DIRTY.set(true);
            schedule();
        }
        WM_TIMER if w.0 == 1 => {
            let _ = KillTimer(h, 1);
            save(false);
        }
        WM_SIZE => layout(h),
        WM_DPICHANGED if l.0 != 0 => {
            let r = *(l.0 as *const RECT);
            font(h);
            let _ = MoveWindow(h, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
        }
        WM_SETFOCUS if !EDIT.get().is_invalid() => {
            let _ = SetFocus(EDIT.get());
        }
        WM_CLOSE if !save(false) => return LRESULT(0),
        WM_QUERYENDSESSION => {
            shutdown();
            return LRESULT(1);
        }
        WM_ENDSESSION if w.0 != 0 => {
            shutdown();
        }
        WM_NCDESTROY => {
            let f = FONT.take();
            if !f.is_invalid() {
                let _ = DeleteObject(f);
            }
            HOST.take();
            EDIT.take();
            BASE.take();
            IME.set(false);
            DIRTY.set(false);
        }
        _ => {}
    }
    DefWindowProcW(h, m, w, l)
}
pub fn shutdown() {
    if !HOST.get().is_invalid() {
        unsafe {
            let _ = SetFocus(HWND::default());
        }
        save(true);
    }
}
#[cfg(not(test))]
fn note_path() -> PathBuf {
    PathBuf::from(widget_data::notes_path())
}
#[cfg(test)]
fn note_path() -> PathBuf {
    std::env::temp_dir()
        .join(format!("macdock-editor-fixture-{}", std::process::id()))
        .join("fixture.txt")
}
pub fn open() {
    unsafe {
        let h = HOST.get();
        if !h.is_invalid() {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
            let _ = SetFocus(EDIT.get());
            return;
        }
        let path = note_path().to_string_lossy().into_owned();
        let Ok(base) = read(Path::new(&path)) else {
            crate::shell::launch(&path);
            return;
        };
        let text = base
            .as_deref()
            .unwrap_or("")
            .trim_start_matches('\u{feff}')
            .replace("\r\n", "\n")
            .replace('\n', "\r\n");
        let Ok(inst) = GetModuleHandleW(None) else {
            return;
        };
        let class = w!("MacDockNotes");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: inst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            ..Default::default()
        });
        let Ok(h) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("MacDock"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            430,
            340,
            None,
            None,
            inst,
            None,
        ) else {
            return;
        };
        HOST.set(h);
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR(wide(&text).as_ptr()),
            WS_CHILD
                | WS_VISIBLE
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32),
            0,
            0,
            1,
            1,
            h,
            None,
            inst,
            None,
        ) else {
            let _ = DestroyWindow(h);
            return;
        };
        if !SetWindowSubclass(edit, Some(input), 1, 0).as_bool()
            || GetWindowTextLengthW(edit) as usize != text.encode_utf16().count()
        {
            let _ = DestroyWindow(h);
            crate::shell::launch(&path);
            return;
        }
        EDIT.set(edit);
        BASE.set(base);
        SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(0), LPARAM(0));
        caption(h, "Notes");
        font(h);
        layout(h);
        if crate::compat::desktop().rounded {
            use windows::Win32::Graphics::Dwm::*;
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                h,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round as *const _ as _,
                4,
            );
        }
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
        let _ = SetFocus(edit);
    }
}
#[test]
fn encoding_and_conflict() {
    let p = PathBuf::from(crate::config::dir()).join("note-test.txt");
    let first = "\u{feff}中文\n🙂";
    assert_eq!(encode(first, "中文\r\n🙂"), first);
    assert_eq!(encode("a\r\n", "b\nc"), "b\r\nc");
    commit(&p, None, first).unwrap();
    fs::write(&p, "external").unwrap();
    assert!(commit(&p, Some(first), "new").is_err());
    assert_eq!(read(&p).unwrap().unwrap(), "external");
    commit(&p, Some("external"), "new").unwrap();
    assert_eq!(read(&p).unwrap().unwrap(), "new");
}

#[test]
#[ignore = "temporary real Windows EDIT with an isolated notes.txt"]
fn notes_live() {
    let p = note_path();
    assert!(p.starts_with(std::env::temp_dir()));
    assert_eq!(p.file_name().unwrap(), "fixture.txt");
    fs::create_dir(p.parent().unwrap()).unwrap();
    clear_with(|| panic!("missing note")).unwrap();
    assert!(!p.exists());
    write_new(&p, "\u{feff}中文\n🙂").unwrap();
    assert_eq!(copy_source().as_deref(), Some("中文\n🙂"));
    clear_with(|| false).unwrap();
    assert_eq!(read(&p).unwrap().as_deref(), Some("\u{feff}中文\n🙂"));
    clear_with(|| true).unwrap();
    assert_eq!(read(&p).unwrap().as_deref(), Some(""));
    fs::write(&p, "original").unwrap();
    unsafe {
        open();
        let h = HOST.get();
        let e = EDIT.get();
        assert!(!e.is_invalid());
        open();
        assert_eq!(HOST.get(), h);
        let set = |s: &str| {
            SendMessageW(e, 0xB1, WPARAM(0), LPARAM(-1));
            SendMessageW(e, 0xC2, WPARAM(1), LPARAM(wide(s).as_ptr() as isize));
        };
        let pump = || {
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < 750 {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        SendMessageW(e, WM_IME_STARTCOMPOSITION, WPARAM(0), LPARAM(0));
        set("中文🙂");
        pump();
        assert_eq!(read(&p).unwrap().unwrap(), "original");
        SendMessageW(e, WM_IME_ENDCOMPOSITION, WPARAM(0), LPARAM(0));
        pump();
        assert_eq!(read(&p).unwrap().unwrap(), "中文🙂");
        set("draft 中文");
        assert_eq!(copy_source().as_deref(), Some("draft 中文"));
        clear_with(|| false).unwrap();
        assert_eq!(editor_text().as_deref(), Some("draft 中文"));
        clear_with(|| true).unwrap();
        pump();
        assert_eq!(read(&p).unwrap().as_deref(), Some(""));
        assert_eq!(editor_text().as_deref(), Some(""));
        assert!(!DIRTY.get());
        set("conflict");
        assert!(clear_with(|| {
            fs::write(&p, "external").unwrap();
            true
        }).is_err());
        assert_eq!(editor_text().as_deref(), Some("conflict"));
        SendMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
        assert!(IsWindow(h).as_bool());
        assert_eq!(read(&p).unwrap().unwrap(), "external");
        shutdown();
        assert!(fs::read_dir(p.parent().unwrap())
            .unwrap()
            .flatten()
            .any(
                |x| x.file_name().to_string_lossy().starts_with("notes-draft-")
                    && fs::read_to_string(x.path()).unwrap() == "conflict"
            ));
        DestroyWindow(h).unwrap();
        assert!(HOST.get().is_invalid());
    }
}
