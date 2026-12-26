//! Resolve Windows App Execution Aliases without starting the application.
//! Used only to group icons. The original shortcut remains the launch target.
use std::fs::OpenOptions;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;
use windows::Win32::{
    Foundation::HANDLE, Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
    System::IO::DeviceIoControl,
};

pub(crate) fn resolve(exe: &str) -> Option<(String, String)> {
    let path = Path::new(exe);
    // No disk probes for normal programs, remote paths or the animation loop.
    if !matches!(path.as_os_str().as_encoded_bytes().get(1), Some(b':'))
        || !path.parent()?.file_name()?.eq_ignore_ascii_case("WindowsApps")
        || !path.extension()?.eq_ignore_ascii_case("exe")
    {
        return None;
    }
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path).ok()?;
    const FSCTL_GET_REPARSE_POINT: u32 = 0x900a8;
    let mut buf = [0u8; 16384];
    let mut len = 0u32;
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()), FSCTL_GET_REPARSE_POINT, None, 0,
            Some(buf.as_mut_ptr().cast()), buf.len() as u32, Some(&mut len), None,
        ).ok()?;
    }
    parse(buf.get(..len as usize)?)
}

fn parse(buf: &[u8]) -> Option<(String, String)> {
    const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000001b;
    let header = buf.get(..12)?;
    let size = u16::from_le_bytes([header[4], header[5]]) as usize;
    // Only interpret the verified v3 layout. Unknown formats keep the old identity.
    if header[..4] != IO_REPARSE_TAG_APPEXECLINK.to_le_bytes()
        || header[8..] != 3u32.to_le_bytes()
        || size + 8 != buf.len() || size % 2 != 0
    {
        return None;
    }
    let words: Vec<_> = buf[12..].chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    if words.last() != Some(&0) { return None; }
    let mut fields = words.split(|v| *v == 0);
    let family = String::from_utf16(fields.next()?).ok()?;
    let id = String::from_utf16(fields.next()?).ok()?;
    let exe = String::from_utf16(fields.next()?).ok()?;
    let (prefix, app) = id.split_once('!')?;
    if family.is_empty() || !prefix.eq_ignore_ascii_case(&family) || app.is_empty()
        || !Path::new(&exe).is_absolute() || !exe.to_ascii_lowercase().ends_with(".exe")
    {
        return None;
    }
    Some((id, exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_complete_app_links() {
        let fields = "Example_abc\0Example_abc!Main\0C:\\Apps\\Example.exe\00\0";
        let mut b = vec![27,0,0,128,0,0,0,0,3,0,0,0];
        b.extend(fields.encode_utf16().flat_map(u16::to_le_bytes));
        let len = (b.len() - 8) as u16;
        b[4..6].copy_from_slice(&len.to_le_bytes());
        assert_eq!(parse(&b), Some(("Example_abc!Main".into(), r"C:\Apps\Example.exe".into())));
        for i in 0..b.len() { assert_eq!(parse(&b[..i]), None); }
        for i in [0, 8, 12] {
            let mut bad = b.clone();
            bad[i] ^= 1;
            assert_eq!(parse(&bad), None);
        }
    }
}
