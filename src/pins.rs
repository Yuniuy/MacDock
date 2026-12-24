//! Read-only Explorer import. Taskband has no public order API. Only consume
//! complete length-delimited records, never pass registry bytes to the shell.
use crate::shell;
use std::path::Path;
const APPS: &str = "shell:AppsFolder\\";
fn records(mut data: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        if data.first() != Some(&0) {
            return None;
        }
        let len = u32::from_le_bytes(data.get(1..5)?.try_into().ok()?) as usize;
        let block = data.get(5..)?.get(..len)?;
        data = &data[5 + len..];
        Some(block)
    })
}
fn strings(block: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for offset in 0..2 {
        let mut word = String::new();
        for pair in block[offset.min(block.len())..].chunks_exact(2) {
            let c = u16::from_le_bytes([pair[0], pair[1]]);
            if c == 0 {
                if word.len() > 3 {
                    out.push(std::mem::take(&mut word))
                }
                word.clear()
            } else if c < 32 {
                word.clear()
            } else {
                word.push(char::from_u32(c as u32).unwrap_or_default())
            }
        }
    }
    out
}
fn ordered(data: &[u8], links: &[String]) -> Vec<String> {
    let mut out = vec![];
    for block in records(data) {
        let words = strings(block);
        if let Some(link) = links
            .iter()
            .filter(|p| {
                let name = Path::new(p)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_lowercase();
                words.iter().any(|w| w.to_lowercase().ends_with(&name))
            })
            .max_by_key(|p| p.len())
        {
            out.push(link.clone());
        } else if let Some(id) = words
            .iter()
            .filter_map(|w| {
                let id = w
                    .rsplit(|c: char| !(c.is_ascii_alphanumeric() || "._-!".contains(c)))
                    .next()?;
                let (pkg, app) = id.split_once('!')?;
                (pkg.contains('_') && !app.is_empty() && !app.contains('!')).then_some(id)
            })
            .min_by_key(|s| s.len())
        {
            out.push(format!("{APPS}{id}"));
        }
    }
    out
}
fn favorites() -> Vec<u8> {
    use windows::{core::w, Win32::System::Registry::*};
    unsafe {
        let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
        let mut size = 0;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        )
        .is_err()
            || size > 4_194_304
        {
            return vec![];
        }
        let mut data = vec![0u8; size as usize];
        if RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .is_err()
        {
            return vec![];
        }
        data.truncate(size as usize);
        data
    }
}
pub fn taskbar() -> Vec<String> {
    let Some(root) = std::env::var_os("APPDATA") else {
        return vec![];
    };
    let files = std::fs::read_dir(
        Path::new(&root).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"),
    );
    let links: Vec<_> = files
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| f.path().into_os_string().into_string().ok())
        .filter(|p| p.to_lowercase().ends_with(".lnk"))
        .collect();
    ordered(&favorites(), &links)
}

#[derive(Default)]
struct Identity {
    spec: String,
    id: Option<String>,
    exe: Option<String>,
    profile: Option<String>,
}
impl Identity {
    fn read(s: &str) -> Self {
        let spec = s.to_lowercase();
        let mut x = Self {
            spec,
            ..Default::default()
        };
        if x.spec.ends_with(".lnk") {
            let (id, p) = shell::shortcut_identity(s);
            x.id = id
                .or_else(|| shell::item_aumid(s))
                .map(|v| v.to_lowercase());
            x.profile = p;
            x.exe = shell::link_target(s).map(|v| v.to_lowercase());
        } else if x.spec.starts_with("shell:appsfolder\\") {
            x.id = Some(x.spec[APPS.len()..].to_owned());
            x.exe = shell::link_target(s).map(|v| v.to_lowercase());
        } else if x.spec.ends_with(".exe") {
            x.exe = Some(x.spec.clone())
        }
        x
    }
    fn same(&self, b: &Self) -> bool {
        self.spec == b.spec
            || self.profile == b.profile
                && (self.id.is_some() && self.id == b.id
                    || self.exe.is_some()
                        && self.exe == b.exe
                        && (self.id.is_none() || b.id.is_none()))
    }
}
pub fn candidate(s: &str) -> bool {
    let p = Path::new(s);
    if !p.is_file() {
        return false;
    }
    match p.extension().and_then(|v| v.to_str()) {
        Some(v) if v.eq_ignore_ascii_case("exe") => true,
        Some(v) if v.eq_ignore_ascii_case("lnk") => {
            let x = Identity::read(s);
            x.exe
                .as_ref()
                .is_some_and(|v| v.ends_with(".exe") && Path::new(v).is_file())
                || x.id.is_some_and(|v| v.contains('!'))
        }
        _ => false,
    }
}
pub fn insert(pins: &mut Vec<String>, at: usize, items: Vec<String>) -> usize {
    let mut known: Vec<_> = pins.iter().map(|s| Identity::read(s)).collect();
    let mut n = 0;
    for item in items {
        if !item.starts_with(APPS) && !candidate(&item) {
            continue;
        }
        let next = Identity::read(&item);
        if known.iter().any(|old| old.same(&next)) {
            continue;
        }
        known.push(next);
        pins.insert((at + n).min(pins.len()), item);
        n += 1;
    }
    n
}
#[test]
fn pin_order_and_truncation() {
    let mut bytes = vec![];
    for s in ["Z.lnk", "Sample_ab!Main", "A.lnk"] {
        let b: Vec<_> = s
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        bytes.push(0);
        bytes.extend((b.len() as u32).to_le_bytes());
        bytes.extend(b);
    }
    bytes.extend([0, 255, 0, 0, 0]);
    assert_eq!(
        ordered(&bytes, &["A.lnk".into(), "Z.lnk".into()]),
        ["Z.lnk", "shell:AppsFolder\\Sample_ab!Main", "A.lnk"]
    );
    let mut p = vec!["old.exe".into()];
    assert_eq!(
        insert(
            &mut p,
            1,
            vec![
                "shell:AppsFolder\\Sample_ab!Main".into(),
                "shell:AppsFolder\\sample_ab!main".into()
            ]
        ),
        1
    );
    assert_eq!(p[0], "old.exe");
}
#[test]
#[ignore = "read-only current Windows pins"]
fn inspect_pins() {
    unsafe {
        let _ = windows::Win32::System::Ole::OleInitialize(None);
    }
    let list = taskbar();
    eprintln!(
        "order {:?}",
        list.iter()
            .map(|s| s.rsplit('\\').next())
            .collect::<Vec<_>>()
    );
    let mut p = vec![];
    let n = insert(&mut p, 0, list.clone());
    assert_eq!(insert(&mut p, n, list), 0);
    eprintln!("imported {n}");
}
