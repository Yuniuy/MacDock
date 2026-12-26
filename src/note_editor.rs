//! Notes and daily tasks share a native Unicode edit control. All HWNDs and drawing
//! resources live on the UI thread. Do not hold a borrow through SendMessage or a
//! dialog, which may dispatch back into the editor.
use crate::{flyout::Ui, gfx, i18n::t, shell::wide, widget_data};
use std::{
    cell::{Cell, RefCell},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    rc::Rc,
};
use tiny_skia::Pixmap;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{
                DRAWITEMSTRUCT, EM_GETMODIFY, EM_SETLIMITTEXT, EM_SETMODIFY, EM_SETSEL, ODS_FOCUS, ODS_SELECTED,
            },
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_TAB},
            WindowsAndMessaging::*,
        },
    },
};

const MAX_UNITS: usize = 2 * 1024 * 1024;
const EDIT: usize = 100;
const DONE: usize = 101;
const CANCEL: usize = 102;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Notes,
    Tasks,
}

impl Kind {
    fn title(self) -> &'static str {
        t(if self == Self::Notes { "Notes" } else { "Daily Tasks" })
    }
    fn path(self) -> PathBuf {
        if self == Self::Notes {
            widget_data::notes_path()
        } else {
            widget_data::tasks_path()
        }
        .into()
    }
}

struct Document {
    path: PathBuf,
    original: Option<String>,
}
fn read(path: &Path) -> io::Result<Option<String>> {
    use std::io::Read;
    // UTF-8 requires at most three bytes per UTF-16 unit, plus a possible
    // BOM. Bound the read itself, including when another editor appends data.
    let limit = (MAX_UNITS * 3 + 3) as u64;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut text = String::new();
    if file.take(limit + 1).read_to_string(&mut text)? as u64 > limit {
        return Err(io::Error::new(ErrorKind::InvalidData, "Note too long"));
    }
    Ok(Some(text))
}
fn newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}
impl Document {
    fn open(path: PathBuf, initial: &str) -> io::Result<(Self, String)> {
        let original = read(&path)?;
        let raw = original.as_deref().unwrap_or(initial);
        let body = newlines(raw.strip_prefix('\u{feff}').unwrap_or(raw)).replace('\n', "\r\n");
        if body.contains('\0') || body.encode_utf16().count() > MAX_UNITS {
            return Err(io::Error::new(ErrorKind::InvalidData, "Invalid note or note too long"));
        }
        Ok((Self { path, original }, body))
    }
    fn save(&mut self, text: &str, overwrite: bool) -> io::Result<()> {
        if !overwrite && read(&self.path)? != self.original {
            return Err(io::Error::new(ErrorKind::AlreadyExists, "File changed externally"));
        }
        let original = self.original.as_deref().unwrap_or_default();
        let mut out = newlines(text);
        if original.contains("\r\n") || !original.contains('\n') {
            out = out.replace('\n', "\r\n");
        }
        if original.starts_with('\u{feff}') {
            out.insert(0, '\u{feff}');
        }
        if overwrite || self.original.as_ref() != Some(&out) {
            widget_data::write_file(&self.path, out.as_bytes())?;
            self.original = Some(out);
        }
        Ok(())
    }
}

type Ink = (u8, u8, u8, u8);
fn color((r, g, b, _): Ink) -> COLORREF {
    COLORREF(u32::from_le_bytes([r, g, b, 0]))
}
#[derive(Clone, Copy)]
struct Palette {
    frame: Ink,
    paper: Ink,
    ink: Ink,
    muted: Ink,
    accent: Ink,
    action: Ink,
}
fn palette(dark: bool, kind: Kind) -> Palette {
    let notes = kind == Kind::Notes;
    if dark {
        Palette {
            frame: (38, 39, 44, 255),
            paper: (49, 50, 56, 255),
            ink: (248, 248, 253, 255),
            muted: (197, 197, 206, 255),
            accent: if notes {
                (255, 202, 82, 255)
            } else {
                (144, 191, 255, 255)
            },
            action: (30, 30, 35, 255),
        }
    } else {
        Palette {
            frame: (243, 244, 248, 255),
            paper: (255, 255, 255, 255),
            ink: (35, 35, 40, 255),
            muted: (90, 91, 102, 255),
            accent: if notes {
                (255, 196, 50, 255)
            } else {
                (24, 107, 224, 255)
            },
            action: if notes { (43, 36, 21, 255) } else { (255, 255, 255, 255) },
        }
    }
}

struct Editor {
    kind: Kind,
    hwnd: HWND,
    edit: HWND,
    done: HWND,
    cancel: HWND,
    scale: Cell<f32>,
    palette: Palette,
    brush: HBRUSH,
    font: Cell<HFONT>,
    document: RefCell<Document>,
    prompting: Cell<bool>,
    dirty: Cell<bool>,
}
thread_local! { static OPEN: RefCell<Vec<Rc<Editor>>>=const{ RefCell::new(Vec::new()) }; }
impl Drop for Editor {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.font.get());
            let _ = DeleteObject(self.brush);
        }
    }
}

fn warning(h: HWND, s: &str) {
    unsafe {
        let _ = MessageBoxW(h, PCWSTR(wide(t(s)).as_ptr()), w!("MacDock"), MB_ICONWARNING | MB_OK);
    }
}

fn chrome(ui: &mut Ui, h: f32, kind: Kind, p: Palette, dirty: bool) {
    let w = ui.w;
    ui.fill(0., 0., w, h, 0., p.frame);
    ui.fill(18., 13., 32., 32., 9., p.accent);
    ui.glyph(
        34.,
        29.,
        if kind == Kind::Notes { '\u{E70F}' } else { '\u{E73A}' },
        16.,
        p.action,
    );
    ui.text_mid(61., 29., kind.title(), 16., 600, p.ink, w - 180.);
    let status = t(if dirty { "Unsaved changes" } else { "Local file" });
    let tw = ui.text_w(status, 12., 500);
    ui.text_mid(w - 21. - tw, 29., status, 12., 500, p.muted, tw + 5.);
    ui.fill(16., 57., w - 32., h - 120., 13., p.paper);
    ui.text_mid(21., h - 31., "Ctrl + S", 12., 500, p.muted, w - 229.);
}

fn paint_button(ui: &mut Ui, h: f32, p: Palette, done: bool, pressed: bool, focus: bool) {
    let label = t(if done { "Save" } else { "Cancel" });
    let fg = if done { p.action } else { p.ink };
    let bg = if done { p.accent } else { p.paper };
    let w = ui.w;
    ui.fill(0., 0., w, h, 0., p.frame);
    if focus {
        ui.fill(0., 0., w, h, 14., p.muted);
    }
    let inset = if pressed { 3.5 } else { 2. };
    ui.fill(inset, inset, w - 2. * inset, h - 2. * inset, 12., bg);
    ui.text_mid(
        (w - ui.text_w(label, 13., 600)) * 0.5,
        h * 0.5,
        label,
        13.,
        600,
        fg,
        w - 8.,
    );
}

unsafe fn paint(dc: HDC, area: RECT, s: f32, draw: impl FnOnce(&mut Ui, f32)) {
    let (w, h) = (
        (area.right - area.left).max(0) as u32,
        (area.bottom - area.top).max(0) as u32,
    );
    let Some(mut pm) = Pixmap::new(w, h) else { return };
    Ui::canvas(&mut pm, s, |ui| draw(ui, h as f32 / s));
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    SetDIBitsToDevice(
        dc,
        0,
        0,
        w,
        h,
        0,
        0,
        0,
        h,
        pm.data().as_ptr().cast(),
        &info,
        DIB_RGB_COLORS,
    );
}

impl Editor {
    unsafe fn layout(&self) {
        let s = GetDpiForWindow(self.hwnd).max(72) as f32 / 96.;
        let px = |d: f32| (d * s).round() as i32;
        if self.scale.replace(s) != s {
            let font = gfx::make_font(gfx::Font {
                face: gfx::ui_face(),
                px: px(16.),
                weight: 400,
            });
            if !font.is_invalid() {
                SendMessageW(self.edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
                let old = self.font.replace(font);
                if !old.is_invalid() {
                    let _ = DeleteObject(old);
                }
            }
        }
        let mut rc = RECT::default();
        if GetClientRect(self.hwnd, &mut rc).is_err() {
            return;
        }
        let (w, h) = (rc.right, rc.bottom);
        let _ = MoveWindow(
            self.edit,
            px(31.),
            px(71.),
            (w - px(62.)).max(1),
            (h - px(148.)).max(1),
            true,
        );
        for (hwnd, right) in [(self.cancel, 198.), (self.done, 104.)] {
            let _ = MoveWindow(hwnd, w - px(right), h - px(49.), px(88.), px(36.), true);
        }
        let _ = InvalidateRect(self.hwnd, None, false);
    }

    unsafe fn mark(&self, dirty: bool) {
        if self.dirty.replace(dirty) != dirty {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
    unsafe fn save(&self) -> bool {
        let len = GetWindowTextLengthW(self.edit).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetWindowTextW(self.edit, &mut buf).max(0) as usize;
        let Ok(text) = String::from_utf16(&buf[..n]) else {
            warning(self.hwnd, "Could not save the file. Your text is still here.");
            return false;
        };
        if n != len {
            warning(self.hwnd, "Could not save the file. Your text is still here.");
            return false;
        }
        let mut result = self.document.borrow_mut().save(&text, false);
        if matches!(&result, Err(e) if e.kind()==ErrorKind::AlreadyExists) {
            let question = t("The file changed elsewhere. Replace it with your edits?");
            if MessageBoxW(
                self.hwnd,
                PCWSTR(wide(question).as_ptr()),
                PCWSTR(wide(self.kind.title()).as_ptr()),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
            ) != IDYES
            {
                return false;
            }
            result = self.document.borrow_mut().save(&text, true);
        }
        if result.is_err() {
            warning(self.hwnd, "Could not save the file. Your text is still here.");
            return false;
        }
        SendMessageW(self.edit, EM_SETMODIFY, WPARAM(0), LPARAM(0));
        self.mark(false);
        widget_data::notify();
        true
    }
    unsafe fn finish(&self, save: bool, close: bool) -> bool {
        if self.prompting.replace(true) {
            return false;
        }
        let ok = if save {
            self.save()
        } else if self.dirty.get() || SendMessageW(self.edit, EM_GETMODIFY, WPARAM(0), LPARAM(0)).0 != 0 {
            match MessageBoxW(
                self.hwnd,
                PCWSTR(wide(t("Save changes before closing?")).as_ptr()),
                PCWSTR(wide(self.kind.title()).as_ptr()),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            ) {
                IDYES => self.save(),
                IDNO => true,
                _ => false,
            }
        } else {
            true
        };
        self.prompting.set(false);
        if ok && close {
            let _ = DestroyWindow(self.hwnd);
        }
        ok
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(e) = OPEN.with(|v| v.borrow().iter().find(|e| e.hwnd == h).cloned()) else {
        return DefWindowProcW(h, msg, wp, lp);
    };
    match msg {
        WM_GETMINMAXINFO if lp.0 != 0 => {
            let s = GetDpiForWindow(h).max(72) as f32 / 96.;
            (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: (344. * s) as i32,
                y: (266. * s) as i32,
            };
        }
        WM_DPICHANGED if lp.0 != 0 => {
            let r = *(lp.0 as *const RECT);
            let _ = SetWindowPos(
                h,
                HWND::default(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            e.layout();
        }
        WM_SIZE if wp.0 != SIZE_MINIMIZED as usize => e.layout(),
        WM_SETFOCUS => {
            let _ = SetFocus(e.edit);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as *mut _);
            SetTextColor(dc, color(e.palette.ink));
            SetBkColor(dc, color(e.palette.paper));
            return LRESULT(e.brush.0 as isize);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut area = RECT::default();
            if GetClientRect(h, &mut area).is_ok() {
                paint(dc, area, e.scale.get(), |ui, ht| {
                    chrome(ui, ht, e.kind, e.palette, e.dirty.get())
                });
            }
            let _ = EndPaint(h, &ps);
        }
        WM_DRAWITEM if lp.0 != 0 && matches!(wp.0, DONE | CANCEL) => {
            let info = &*(lp.0 as *const DRAWITEMSTRUCT);
            paint(info.hDC, info.rcItem, e.scale.get(), |ui, ht| {
                paint_button(
                    ui,
                    ht,
                    e.palette,
                    wp.0 == DONE,
                    info.itemState.0 & ODS_SELECTED.0 != 0,
                    info.itemState.0 & ODS_FOCUS.0 != 0,
                )
            });
            return LRESULT(1);
        }
        WM_COMMAND => match wp.0 & 0xffff {
            EDIT if wp.0 >> 16 == EN_CHANGE as usize => e.mark(true),
            DONE => {
                e.finish(true, true);
            }
            CANCEL => {
                e.finish(false, true);
            }
            _ => {}
        },
        WM_CLOSE => {
            e.finish(false, true);
        }
        WM_QUERYENDSESSION => return LRESULT((!e.dirty.get() || e.finish(true, false)) as isize),
        WM_NCDESTROY => {
            OPEN.with(|v| v.borrow_mut().retain(|e| e.hwnd != h));
            return DefWindowProcW(h, msg, wp, lp);
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    LRESULT(0)
}

pub fn allow_exit() -> bool {
    let editors = OPEN.with(|v| v.borrow().clone());
    editors.iter().all(|e| unsafe { e.finish(false, true) })
}

pub fn handle_key(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN {
        return false;
    }
    let Some(e) = OPEN.with(|v| {
        v.borrow()
            .iter()
            .find(|e| [e.hwnd, e.edit, e.done, e.cancel].contains(&msg.hwnd))
            .cloned()
    }) else {
        return false;
    };
    let key = msg.wParam.0 as u16;
    unsafe {
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        if ctrl && key == b'S' as u16 {
            e.finish(true, false);
        } else if ctrl && key == b'A' as u16 && msg.hwnd == e.edit {
            SendMessageW(e.edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
        } else if key == VK_ESCAPE.0 {
            e.finish(false, true);
        } else if key == VK_TAB.0 {
            return IsDialogMessageW(e.hwnd, msg).as_bool();
        } else if key == VK_RETURN.0 && (msg.hwnd == e.done || msg.hwnd == e.cancel) {
            e.finish(msg.hwnd == e.done, true);
        } else {
            return false;
        }
    }
    true
}

pub fn open(kind: Kind) {
    let existing = OPEN.with(|v| v.borrow().iter().find(|e| e.kind == kind).cloned());
    if let Some(e) = existing {
        unsafe {
            if IsIconic(e.hwnd).as_bool() {
                let _ = ShowWindow(e.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(e.hwnd);
            let _ = SetFocus(e.edit);
        }
        return;
    }
    let initial = if kind == Kind::Tasks {
        widget_data::tasks_header()
    } else {
        ""
    };
    let Ok((document, text)) = Document::open(kind.path(), initial) else {
        warning(
            HWND::default(),
            "This file could not be opened safely. Use a UTF-8 text file under 2 million characters.",
        );
        return;
    };
    unsafe {
        match create(kind, document, &text) {
            Ok(e) => {
                let _ = ShowWindow(e.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(e.hwnd);
                let _ = SetFocus(e.edit);
                SendMessageW(e.edit, EM_SETSEL, WPARAM(text.encode_utf16().count()), LPARAM(-1));
            }
            Err(_) => warning(HWND::default(), "The editor could not open. No changes were made."),
        }
    }
}

unsafe fn create(kind: Kind, document: Document, text: &str) -> windows::core::Result<Rc<Editor>> {
    let module = GetModuleHandleW(None)?;
    let class = w!("MacDock.Notes");
    RegisterClassW(&WNDCLASSW {
        hInstance: module.into(),
        lpszClassName: class,
        lpfnWndProc: Some(proc),
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        ..Default::default()
    });
    let mut pointer = POINT::default();
    let _ = GetCursorPos(&mut pointer);
    let monitor = MonitorFromPoint(pointer, MONITOR_DEFAULTTOPRIMARY);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    GetMonitorInfoW(monitor, &mut mi).ok()?;
    let r = mi.rcWork;
    let h = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        class,
        PCWSTR(wide(&format!("{}  ·  MacDock", kind.title())).as_ptr()),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        r.left,
        r.top,
        320,
        240,
        HWND::default(),
        HMENU::default(),
        module,
        None,
    )?;
    let s = GetDpiForWindow(h).max(72) as f32 / 96.;
    let w = ((492. * s) as i32).min(r.right - r.left);
    let height = ((426. * s) as i32).min(r.bottom - r.top);
    let _ = SetWindowPos(
        h,
        HWND::default(),
        (r.left + r.right - w) / 2,
        (r.top + r.bottom - height) / 2,
        w,
        height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let child = |class: PCWSTR, title: &str, style: i32, id: usize| {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            PCWSTR(wide(title).as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(style as u32),
            0,
            0,
            1,
            1,
            h,
            HMENU(id as *mut _),
            module,
            None,
        )
    };
    let children = (|| -> windows::core::Result<_> {
        Ok((
            child(
                w!("EDIT"),
                "",
                ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | WS_VSCROLL.0 as i32,
                EDIT,
            )?,
            child(w!("BUTTON"), t("Save"), BS_OWNERDRAW, DONE)?,
            child(w!("BUTTON"), t("Cancel"), BS_OWNERDRAW, CANCEL)?,
        ))
    })();
    let (edit, done, cancel) = match children {
        Ok(c) => c,
        Err(err) => {
            let _ = DestroyWindow(h);
            return Err(err);
        }
    };
    SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(MAX_UNITS), LPARAM(0));
    if let Err(err) = SetWindowTextW(edit, PCWSTR(wide(text).as_ptr())) {
        let _ = DestroyWindow(h);
        return Err(err);
    }
    let dark = crate::sysctl::dark();
    let p = palette(dark, kind);
    for (key, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32),
        (DWMWA_CAPTION_COLOR, color(p.frame).0),
        (DWMWA_TEXT_COLOR, color(p.ink).0),
    ] {
        // Unsupported attributes on Windows 10 leave the native title bar intact.
        let _ = DwmSetWindowAttribute(h, key, (&value as *const u32).cast(), 4);
    }
    let e = Rc::new(Editor {
        kind,
        hwnd: h,
        edit,
        done,
        cancel,
        scale: Cell::new(0.),
        palette: p,
        brush: CreateSolidBrush(color(p.paper)),
        font: Cell::new(HFONT::default()),
        document: RefCell::new(document),
        prompting: Cell::new(false),
        dirty: Cell::new(false),
    });
    OPEN.with(|v| v.borrow_mut().push(e.clone()));
    e.layout();
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_path(name: &str) -> PathBuf {
        PathBuf::from(crate::config::dir()).join(format!("editor-{name}.txt"))
    }

    #[test]
    fn safe_unicode_and_external_changes() {
        let path = test_path("roundtrip");
        let original = "\u{feff}一行字\n🎵";
        widget_data::write_file(&path, original.as_bytes()).unwrap();
        let (mut doc, body) = Document::open(path.clone(), "").unwrap();
        assert_eq!(body, "一行字\r\n🎵");
        doc.save("下一行\r\n🎵", false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "\u{feff}下一行\n🎵");
        widget_data::write_file(&path, b"[x] done").unwrap();
        assert_eq!(doc.save("discard", false).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[x] done");
        doc.save("中文\nEnglish", true).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "\u{feff}中文\nEnglish");
    }

    #[test]
    fn confirmed_overwrite_also_restores_text_unchanged_in_the_editor() {
        let path = test_path("restore");
        widget_data::write_file(&path, b"original").unwrap();
        let (mut doc, text) = Document::open(path.clone(), "").unwrap();
        widget_data::write_file(&path, b"external").unwrap();
        assert_eq!(doc.save(&text, false).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external");
        doc.save(&text, true).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
    }

    #[test]
    fn invalid_files_are_never_truncated() {
        let path = test_path("reject");
        for invalid in [b"abc\0xyz".as_slice(), b"\xff\xfef", &vec![b'A'; MAX_UNITS + 1]] {
            widget_data::write_file(&path, invalid).unwrap();
            assert!(Document::open(path.clone(), "").is_err());
            assert_eq!(std::fs::read(&path).unwrap(), invalid);
        }
    }

    #[test]
    #[ignore = "creates invisible native controls in the test profile"]
    fn edit_control_roundtrip() {
        let path = test_path("native");
        let (document, text) = Document::open(path.clone(), "").unwrap();
        unsafe {
            let e = create(Kind::Notes, document, &text).unwrap();
            assert!(!IsWindowVisible(e.hwnd).as_bool());
            // WM_SETTEXT intentionally skips EN_CHANGE for a multiline EDIT.
            SendMessageW(e.edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
            SendMessageW(
                e.edit,
                windows::Win32::UI::Controls::EM_REPLACESEL,
                WPARAM(1),
                LPARAM(w!("随手记\r\n第二行").0 as isize),
            );
            assert!(e.dirty.get());
            assert!(e.finish(true, false));
            assert!(!e.dirty.get());
            assert_eq!(std::fs::read_to_string(path).unwrap(), "随手记\r\n第二行");
            assert!(e.finish(false, true));
            assert!(OPEN.with(|v| v.borrow().is_empty()));
        }
    }
}
