//! Read-only Explorer import. Taskband has no public order API. Only consume
//! complete length-delimited records, never pass registry bytes to the shell.
use crate::shell;
pub(crate) mod profiles;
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
fn taskbar_links() -> Vec<String> {
    let Some(root) = std::env::var_os("APPDATA") else {
        return vec![];
    };
    let files = std::fs::read_dir(
        Path::new(&root).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"),
    );
    files
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| f.path().into_os_string().into_string().ok())
        .filter(|p| p.to_lowercase().ends_with(".lnk"))
        .collect()
}
pub fn taskbar() -> Vec<String> {
    ordered(&favorites(), &taskbar_links())
}

#[derive(Default)]
pub(crate) struct Identity {
    spec: String,
    pub id: Option<String>,
    pub exe: Option<String>,
    pub profile: Option<String>,
    // None means unreadable, not "no arguments". Don't collapse such shortcuts.
    args: Option<String>,
}

impl Identity {
    pub fn read(s: &str) -> Self {
        let mut x = Self {
            spec: s.to_lowercase(),
            args: Some(String::new()),
            ..Default::default()
        };
        if x.spec.ends_with(".lnk") {
            let link = shell::shortcut_identity(s);
            x.args = link.as_ref().map(|(_, args)| args.trim().to_owned());
            x.profile = x.args.as_deref().and_then(shell::profile_directory);
            x.id = link.and_then(|(id, _)| id).or_else(|| shell::item_aumid(s));
            x.exe = shell::link_target(s);
        } else if x.spec.starts_with("shell:appsfolder\\") && s.len() > APPS.len() {
            let id = &s[APPS.len()..];
            x.id = Some(id.to_owned());
            x.exe = if shell::eq_ic(id, "Microsoft.Windows.Explorer") {
                Some(format!("{}\\explorer.exe", std::env::var("WINDIR").unwrap_or("C:\\Windows".into())))
            } else {
                shell::link_target(s).filter(|t| t.to_ascii_lowercase().ends_with(".exe"))
            };
        } else if x.spec.ends_with(".exe") {
            x.exe = Some(s.to_owned());
        }
        if let Some((id, exe)) = x.exe.as_deref().and_then(crate::app_alias::resolve) {
            x.id.get_or_insert(id);
            x.exe = Some(exe);
        }
        x
    }

    fn same(&self, b: &Self) -> bool {
        if self.spec == b.spec { return true; }
        if self.args.is_none() || self.args != b.args || self.profile != b.profile {
            return false;
        }
        match (&self.id, &b.id) {
            (Some(a), Some(b)) => shell::eq_ic(a, b),
            _ => self.exe.as_deref().zip(b.exe.as_deref())
                .is_some_and(|(a,b)| shell::eq_ic(a,b)),
        }
    }
}

/// Pinning from a menu uses the same identity test as import and drop.
/// Unlike external files, internal launch specs have already been validated.
pub fn remove_matching(pins: &mut Vec<String>, spec: &str) -> bool {
    let id=Identity::read(spec);
    let old=pins.len();
    pins.retain(|p|!Identity::read(p).same(&id));
    pins.len()!=old
}

pub fn contains(pins: &[String], spec: &str) -> bool {
    let id = Identity::read(spec);
    pins.iter().any(|p| Identity::read(p).same(&id))
}
pub fn candidate(s: &str) -> bool {
    let p = Path::new(s);
    if p.is_dir() { return true; }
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
/// External drop moves matching pins; import remains append-only. Keep the original
/// shortcut (including its arguments and icon) when the identity matches.
pub fn relocate(pins:&mut Vec<String>, at:usize, items:Vec<String>)->bool{
    let mut at=at.min(pins.len());
    let mut ids:Vec<_>=pins.iter().map(|x|Identity::read(x)).collect();
    let mut result=pins.clone();
    let mut batch=Vec::new();
    let mut seen:Vec<Identity>=Vec::new();
    for item in items.into_iter().filter(|p|candidate(p)){
        let id=Identity::read(&item);
        if seen.iter().any(|old|old.same(&id)){continue;}
        if let Some(i)=ids.iter().position(|old|old.same(&id)){
            ids.remove(i);
            if i<at{at-=1;}
            batch.push(result.remove(i));
        }else{batch.push(item);}
        seen.push(id);
    }
    result.splice(at..at,batch);
    if result==*pins{return false;}
    *pins=result;
    true
}
#[test]
fn folder_and_external_reorder(){
    let a=std::env::temp_dir().to_string_lossy().into_owned();
    let b=std::env::current_exe().unwrap().to_string_lossy().into_owned();
    let mut p=vec![a.clone(),b.clone()];
    assert!(relocate(&mut p,2,vec![a.clone(),a.clone()]));
    assert_eq!(p,[b.clone(),a.clone()]);
    assert!(!relocate(&mut p,1,vec![a.clone()]));
    assert_eq!(insert(&mut p,2,vec![a.clone(),b.clone()]),0);
    assert!(relocate(&mut p,0,vec![a.clone()]));
    assert_eq!(p,[a,b]);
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
fn distinct_launch_options_survive() {
    let base = Identity { spec: "app.lnk".into(), id: Some("Example".into()),
        exe: Some(r"C:\example.exe".into()), args: Some(String::new()), ..Default::default() };
    let mut b = Identity { spec: "other.lnk".into(), id: Some("example".into()),
        exe: Some(r"C:\example.exe".into()), args: Some(String::new()), ..Default::default() };
    assert!(base.same(&b));
    b.args = Some("--private".into());
    assert!(!base.same(&b));
    b.args = None;
    assert!(!base.same(&b));
    b.args = Some(String::new());
    b.profile = Some("Work".into());
    assert!(!base.same(&b));
    b.profile = None;
    b.id = Some("Other".into());
    assert!(!base.same(&b));
    b.id = None;
    b.exe = Some(r"D:\example.exe".into());
    assert!(!base.same(&b));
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
