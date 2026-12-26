//! Prefer Explorer's profile shortcut for a running browser. A window
//! AppID need not be a registered AppsFolder launch target.
use super::{taskbar_links, Identity};
use crate::shell;
use std::sync::mpsc;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

fn profile_id(exe: &str, id: &str) -> bool {
    let Some(name) = std::path::Path::new(exe).file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if !["chrome.exe", "msedge.exe", "brave.exe", "vivaldi.exe"]
        .iter()
        .any(|v| shell::eq_ic(v, name))
    {
        return false;
    }
    let Some((_, suffix)) = id.rsplit_once('.') else {
        return false;
    };
    let suffix = suffix.to_ascii_lowercase();
    suffix == "default"
        || suffix
            .strip_prefix("profile")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|v| v.is_ascii_digit()))
}

#[derive(Clone, Debug)]
pub(crate) struct ProfilePin {
    pub path: String,
    pub directory: String,
    id: String,
    exe: String,
}

// A Chromium window's AppID need not be registered in AppsFolder. Preserve the
// actual link (icon and extra switches) instead of constructing a command.
fn profile_links(paths: &[String]) -> Vec<ProfilePin> {
    paths
        .iter()
        .filter_map(|path| {
            let Identity {
                id: Some(id),
                profile: Some(directory),
                exe: Some(exe),
                ..
            } = Identity::read(path)
            else {
                return None;
            };
            if !profile_id(&exe, &id) || !shell::eq_ic(id.rsplit('.').next()?, &directory.replace(' ', "")) {
                return None;
            }
            Some(ProfilePin {
                id,
                directory,
                exe,
                path: path.clone(),
            })
        })
        .collect()
}

fn matching_link<'a>(links: &'a [ProfilePin], exe: &str, id: &str) -> Option<&'a ProfilePin> {
    let mut matches = links
        .iter()
        .filter(|p| shell::eq_ic(exe, &p.exe) && shell::eq_ic(id, &p.id));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

#[derive(Default)]
struct Profiles {
    links: Vec<ProfilePin>,
    pending: Option<mpsc::Receiver<Vec<ProfilePin>>>,
    last: Option<std::time::Instant>,
}

impl Profiles {
    fn refresh(&mut self) {
        if let Some(rx) = self.pending.take() {
            match rx.try_recv() {
                Ok(rows) => self.links = rows,
                Err(mpsc::TryRecvError::Empty) => self.pending = Some(rx),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        if self.pending.is_some() || self.last.is_some_and(|t| t.elapsed().as_secs() < 60) {
            return;
        }
        self.last = Some(std::time::Instant::now());
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let _ = std::thread::Builder::new()
            .name("profile-pins".into())
            .spawn(move || unsafe {
                if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() {
                    let links = profile_links(&taskbar_links());
                    CoUninitialize();
                    let _ = tx.send(links);
                }
            });
    }
}

/// The regular Dock refresh collects completed results. No blocking Shell
/// enumeration on the UI thread, no polling thread when the browser is closed.
pub(crate) fn running_link(exe: &str, id: &str) -> Option<ProfilePin> {
    if !profile_id(exe, id) {
        return None;
    }
    thread_local! {
        static CACHE: std::cell::RefCell<Profiles> = Default::default();
    }
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        cache.refresh();
        matching_link(&cache.links, exe, id).cloned()
    })
}

#[cfg(test)]
fn profile_test_link(path: &std::path::Path, target: &str, args: &str, id: &str, icon: Option<&str>) {
    use windows::{
        core::{Interface, PCWSTR, PROPVARIANT},
        Win32::{
            Storage::EnhancedStorage::PKEY_AppUserModel_ID,
            System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER},
            UI::Shell::{IShellLinkW, PropertiesSystem::IPropertyStore, ShellLink},
        },
    };
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.SetPath(PCWSTR(shell::wide(target).as_ptr())).unwrap();
        link.SetArguments(PCWSTR(shell::wide(args).as_ptr())).unwrap();
        if let Some(ico) = icon {
            link.SetIconLocation(PCWSTR(shell::wide(ico).as_ptr()), 0).unwrap();
        }
        let store: IPropertyStore = link.cast().unwrap();
        store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(id)).unwrap();
        store.Commit().unwrap();
        let save: IPersistFile = link.cast().unwrap();
        save.Save(PCWSTR(shell::wide(path.to_str().unwrap()).as_ptr()), true)
            .unwrap();
    }
}

#[test]
fn chrome_pins_keep_their_profile_arguments_and_distinct_icons() {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
    }
    let _com = Apartment;
    let dir = std::path::PathBuf::from(crate::config::dir()).join("profile-fixture");
    std::fs::create_dir_all(&dir).unwrap();
    // An inert target suffices. Never launch any file or touch the real taskbar.
    let target = dir.join("chrome.exe");
    std::fs::write(&target, []).unwrap();
    let exe = target.to_str().unwrap();
    let ico = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/icon-sizes.ico");
    let ico = ico.to_str().unwrap();
    let first = dir.join("Personal.lnk");
    let second = dir.join("测试 Profile 1.lnk");
    let id_a = "Chrome.Test.Default";
    let id_b = "Chrome.Test.Profile1";
    profile_test_link(&first, exe, "--profile-directory=Default", id_a, None);
    profile_test_link(&second, exe, r#"--profile-directory="Profile 1""#, id_b, Some(ico));
    let a = first.to_str().unwrap().to_owned();
    let b = second.to_str().unwrap().to_owned();
    let links = vec![a.clone(), b.clone()];
    let known = profile_links(&links);
    let (tx, rx) = mpsc::channel();
    let mut cache = Profiles {
        links: Vec::new(),
        pending: Some(rx),
        last: Some(std::time::Instant::now()),
    };
    cache.refresh();
    assert!(cache.pending.is_some() && cache.links.is_empty());
    tx.send(known.clone()).unwrap();
    cache.refresh();
    assert!(cache.pending.is_none());
    assert_eq!(matching_link(&cache.links, exe, id_b).unwrap().directory, "Profile 1");
    assert_eq!(matching_link(&known, exe, id_a).unwrap().path, a);
    assert_eq!(matching_link(&known, exe, id_b).unwrap().path, b);
    assert!(matching_link(&known, "different.exe", id_b).is_none());
    assert!(matching_link(&known, exe, "Chrome.Test.Profile2").is_none());
    assert_eq!(Identity::read(&b).profile.as_deref(), Some("Profile 1"));
    let custom = crate::gfx::image_file(ico, 64).unwrap();
    assert!(shell::icon(&b, 64).is_some_and(|img| img.data() == custom.data()));
    let another = dir.join("Other.lnk");
    profile_test_link(
        &another,
        exe,
        r#"--profile-directory="Profile 1" --incognito"#,
        id_b,
        None,
    );
    let ambiguous = vec![b, another.to_string_lossy().into_owned()];
    assert!(matching_link(&profile_links(&ambiguous), exe, id_b).is_none());
}
