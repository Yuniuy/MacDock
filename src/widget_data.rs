//! What the desktop widgets show that takes more than a cheap call: now playing (a media session read on a
//! shared worker every 2 s while the Dock or a Now Playing tile needs it), the weather (Open-Meteo, no key, fetched on a worker
//! at most every 30 minutes per city), and the notes and daily tasks, which are plain text files beside
//! config.json (notes.txt, tasks.txt) so any editor can change them; they are read again only when the
//! file's time changes. Workers post WM_WIDGET_DATA to the widget window when something new arrived.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_WIDGET_DATA: u32 = WM_APP + 7;

static NOTIFY: AtomicIsize = AtomicIsize::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);

/// The widget window, told when a worker has something new.
pub fn set_notify(hwnd: HWND) {
    NOTIFY.store(hwnd.0 as isize, Ordering::Relaxed);
}

/// A game is fullscreen: the workers stop reading.
pub fn set_paused(on: bool) {
    PAUSED.store(on, Ordering::Relaxed);
}

pub(crate) fn notify() {
    let h = NOTIFY.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), WM_WIDGET_DATA, WPARAM(0), LPARAM(0));
        }
    }
}

// Local counters only. A single in-flight read per metric serves all monitors.
type Counters = HashMap<windows::core::GUID,(u64,u64)>;
fn adapters() -> Option<Counters> {
    use windows::Win32::NetworkManagement::IpHelper::{GetIfTable2,FreeMibTable};
    unsafe {
        let mut p = std::ptr::null_mut();
        if GetIfTable2(&mut p).0 != 0 || p.is_null() { return None; }
        let rows = std::slice::from_raw_parts(std::ptr::addr_of!((*p).Table).cast::<windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2>(), (*p).NumEntries as usize);
        let result = rows.iter().filter(|r| r.OperStatus.0 == 1 &&
            r.InterfaceAndOperStatusFlags._bitfield & 1 != 0)
            .map(|r| (r.InterfaceGuid,(r.InOctets,r.OutOctets))).collect();
        FreeMibTable(p.cast());
        Some(result)
    }
}

fn speed(prev: &Counters, next: &Counters, dt:f64) -> Option<[u64;2]> {
    if !(0.25..=20.).contains(&dt) { return None; }
    let mut delta = [0u64;2];
    for (id,(rx,tx)) in next {
        if let Some((a,b)) = prev.get(id) {
            delta[0] = delta[0].saturating_add(rx.saturating_sub(*a));
            delta[1] = delta[1].saturating_add(tx.saturating_sub(*b));
        }
    }
    Some(delta.map(|v| (v as f64/dt).round() as u64))
}

fn drives() -> Vec<(char,u64,u64)> {
    use windows::Win32::Storage::FileSystem::{GetLogicalDrives,GetDriveTypeW,GetDiskFreeSpaceExW};
    let mut list = vec![];
    unsafe {
        let mask = GetLogicalDrives();
        for i in 0..26 {
            if mask & (1<<i) == 0 { continue; }
            let letter = b'A'+i;
            let path = [letter as u16,58,92,0];
            let root = windows::core::PCWSTR(path.as_ptr());
            if GetDriveTypeW(root) != 3 { continue; } // local fixed volumes only
            let (mut free,mut total) = (0,0);
            if GetDiskFreeSpaceExW(root,None,Some(&mut total),Some(&mut free)).is_ok() && total>0 {
                list.push((letter as char,free,total));
            }
        }
    }
    list
}

#[derive(Default)]
struct Readout {
    last: Option<(Instant,Counters)>,
    rate: Option<[u64;2]>,
    disks: Vec<(char,u64,u64)>,
    next: [Option<Instant>;2],
    busy: [bool;2],
}
pub fn readout(network:bool) -> (Option<[u64;2]>,Vec<(char,u64,u64)>) {
    static CACHE: OnceLock<Mutex<Readout>> = OnceLock::new();
    let state = CACHE.get_or_init(Default::default);
    let mut m = state.lock().unwrap_or_else(|e|e.into_inner());
    let i = network as usize;
    if !m.busy[i] && m.next[i].is_none_or(|at| Instant::now()>=at) && !PAUSED.load(Ordering::Relaxed) {
        m.busy[i] = true;
        if std::thread::Builder::new().name("widget-counters".into()).spawn(move || {
            let counters = network.then(adapters).flatten();
            let disks = (!network).then(drives);
            let now = Instant::now();
            let mut m = state.lock().unwrap_or_else(|e|e.into_inner());
            if let Some(list) = disks { m.disks=list; }
            if network {
                m.rate = m.last.as_ref().zip(counters.as_ref()).and_then(|((at,prev),next)|
                    speed(prev,next,now.duration_since(*at).as_secs_f64()));
                m.last = counters.map(|v|(now,v));
            }
            m.busy[i] = false;
            m.next[i] = Some(now + Duration::from_secs(if network {4} else {29}));
            drop(m);
            notify();
        }).is_err() { m.busy[i]=false; }
    }
    if network { (m.rate,vec![]) } else { (None,m.disks.clone()) }
}

#[test]
fn adapter_reset_or_new_vpn_cannot_spike_speed() {
    let key = windows::core::GUID::from_u128(1);
    let a = HashMap::from([(key,(900,100))]);
    let b = HashMap::from([(key,(100,600)),(windows::core::GUID::from_u128(2),(8000,8000))]);
    assert_eq!(speed(&a,&b,5.),Some([0,100]));
    assert_eq!(speed(&a,&b,60.),None);
}

#[test]
#[ignore]
fn local_metrics_live() {
    assert!(adapters().is_some());
    assert!(drives().iter().any(|(id,free,total)| *id=='C' && free<=total));
}

fn com() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
}

// ------------------------------------------------------------------ now playing

impl Media {
    pub fn can(&self,index:u8)->bool {index<3 && self.buttons & (1<<index)!=0}
}
#[derive(Clone)]
pub struct Media {
    pub buttons:u8,
    pub(crate) source:String,
    pub liked:Option<bool>,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub art: Option<Arc<Pixmap>>,
}

static MEDIA: Mutex<Option<Media>> = Mutex::new(None);
static MEDIA_GEN: AtomicU64 = AtomicU64::new(0);
static MEDIA_WANT: AtomicBool = AtomicBool::new(false);
// A single pending signal survives a callback arriving during the media read.
static MEDIA_KICK: (Mutex<bool>, std::sync::Condvar) =
    (Mutex::new(false),std::sync::Condvar::new());

pub(crate) fn kick_media() {
    *MEDIA_KICK.0.lock().unwrap()=true;
    MEDIA_KICK.1.notify_one();
}
static MEDIA_STARTED: OnceLock<()> = OnceLock::new();
static MEDIA_DOCKS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
static DOCK_MEDIA: Mutex<Option<Media>> = Mutex::new(None);
static DOCK_GEN: AtomicU64 = AtomicU64::new(0);

fn ensure_media() {
    MEDIA_STARTED.get_or_init(|| {
        let _=std::thread::Builder::new().name("widget-media".into()).spawn(media_worker);
    });
}

// Separate consumers so closing the widget does not stop visible Dock players.
pub fn dock_listen(hwnd: HWND, on: bool) {
    let id=hwnd.0 as isize;
    let mut docks=MEDIA_DOCKS.lock().unwrap();
    docks.retain(|&old|old!=id);
    if on && id!=0 {
        docks.push(id);
        drop(docks);
        ensure_media();
        kick_media();
    }
}

pub fn song_changed(generation:u64)->bool {DOCK_GEN.load(Ordering::Acquire)!=generation}

pub fn dock_song(generation: &mut u64, current: &mut Option<Media>) {
    let next=DOCK_GEN.load(Ordering::Acquire);
    if next!=*generation {
        *current=DOCK_MEDIA.lock().unwrap().clone();
        *generation=next;
    }
}

type MusicSession=windows::Media::Control::GlobalSystemMediaTransportControlsSession;
fn read_media(s:&MusicSession,prev: Option<&Media>, retry_art: bool) -> Option<Media> {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback;
    use windows::Storage::Streams::DataReader;
    let source=s.SourceAppUserModelId().ok()?.to_string();
    let p = crate::music::wait(s.TryGetMediaPropertiesAsync().ok()?,700)?;
    let title = p.Title().ok()?.to_string();
    if title.trim().is_empty() {
        return None;
    }
    let mut artist = p.Artist().map(|a| a.to_string()).unwrap_or_default();
    if artist.trim().is_empty(){
        if let Some(old)=prev.filter(|m|m.source==source && m.title==title){artist=old.artist.clone();}
    }
    if artist.is_empty() {
        let id = s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default();
        artist = crate::shell::friendly_name(None, Some(&id), &id);
    }
    let info=s.GetPlaybackInfo().ok()?;
    let playing=info.PlaybackStatus().ok()?==Playback::Playing;
    let buttons=info.Controls().map(|c|{
        let prev=c.IsPreviousEnabled().unwrap_or(false);
        let toggle=c.IsPlayPauseToggleEnabled().unwrap_or(false) ||
            if playing {c.IsPauseEnabled().unwrap_or(false)} else {c.IsPlayEnabled().unwrap_or(false)};
        let next=c.IsNextEnabled().unwrap_or(false);
        (prev as u8) | (toggle as u8)<<1 | (next as u8)<<2
    }).unwrap_or(7);
    // the art is decoded once per song
    let art = match prev.filter(|m| m.source == source && m.title == title && m.artist == artist) {
        Some(m) if m.art.is_some() || !retry_art => m.art.clone(),
        _ => (|| -> Option<Arc<Pixmap>> {
            let stream = crate::music::wait(p.Thumbnail().ok()?.OpenReadAsync().ok()?,350)?;
            let size = u32::try_from(stream.Size().ok()?).ok()?;
            if size == 0 || size > 8 << 20 {
                return None;
            }
            let r = DataReader::CreateDataReader(&stream).ok()?;
            if crate::music::wait(windows::core::Interface::cast::<windows::Foundation::IAsyncOperation<u32>>(&r.LoadAsync(size).ok()?).ok()?,450)?!=size {return None}
            let mut buf = vec![0u8; size as usize];
            r.ReadBytes(&mut buf).ok()?;
            crate::gfx::image_bytes(&buf, 256).map(Arc::new)
        })(),
    };
    Some(Media { source, title, artist, playing, art, liked:None, buttons })
}

#[cfg(test)]
pub fn test_song()->Option<Media>{
    let s=crate::fly_cc::music_session(None)?;
    let m=read_media(&s,None,true)?;
    update_clock(Some(&s),Some(&m));
    Some(m)
}

fn same(a: &Option<Media>, b: &Option<Media>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.source == b.source && a.title == b.title && a.artist == b.artist && a.playing == b.playing && a.buttons==b.buttons && a.liked==b.liked && a.art.is_some() == b.art.is_some(),
        _ => false,
    }
}

mod likes;

// Notify the existing worker, never touch the database on a WinRT callback.
struct Watch(MusicSession,windows::Foundation::EventRegistrationToken,Option<windows::Foundation::EventRegistrationToken>);
impl Drop for Watch {
    fn drop(&mut self){
        let _=self.0.RemoveMediaPropertiesChanged(self.1);
        if let Some(token)=self.2 {let _=self.0.RemovePlaybackInfoChanged(token);}
    }
}
impl Watch {
    fn new(s:&MusicSession)->Option<Self>{
        use windows::Media::Control::MediaPropertiesChangedEventArgs;
        let handler=windows::Foundation::TypedEventHandler::<MusicSession,MediaPropertiesChangedEventArgs>::new(|_,_|{
            kick_media();
            Ok(())
        });
        let changed=s.MediaPropertiesChanged(&handler).ok()?;
        let playback=windows::Foundation::TypedEventHandler::<MusicSession,windows::Media::Control::PlaybackInfoChangedEventArgs>::new(|_,_|{
            kick_media();
            Ok(())
        });
        Some(Self(s.clone(),changed,s.PlaybackInfoChanged(&playback).ok()))
    }
}

// Only the existing media worker accesses WinRT and local lyric files.
type Lines=Arc<Vec<(u64,String)>>;
struct Clock {
    key:(String,String,String), sample:Instant, pos:u64, end:u64, playing:bool, lines:Lines,
}
static CLOCK:Mutex<Option<Clock>>=Mutex::new(None);

fn parse_lrc(text:&str)->Lines {
    let mut out=Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().take(2000) {
        let mut tail=line.trim();
        let mut stamps=Vec::new();
        while let Some((stamp,rest))=tail.strip_prefix('[').and_then(|s|s.split_once(']')) {
            tail=rest;
            if let Some((min,sec))=stamp.split_once(':') {
                if let (Ok(m),Ok(s))=(min.parse::<u32>(),sec.parse::<f64>()) {
                    if m<1440 && (0.0..60.0).contains(&s) {
                        stamps.push(m as u64*60000+(s*1000.).round() as u64);
                    }
                }
            }
            if stamps.len()>=12 {break;}
        }
        for ms in stamps {
            out.push((ms,tail.trim().chars().take(128).collect()));
            if out.len()>=2000 {break;}
        }
        if out.len()>=2000 {break;}
    }
    out.sort_by_key(|x|x.0);
    Arc::new(out)
}

fn local_lines(m:&Media)->Lines {
    use std::io::Read;
    if let Some(home)=std::env::var_os("USERPROFILE") {
        let dir=std::path::PathBuf::from(home).join("Music");
        for name in [format!("{} - {}",m.artist,m.title),m.title.clone()] {
            if name.contains(['/', '\\', ':', '*','?','"','<','>','|']) || name.len()>240 {continue;}
            let mut data=String::new();
            if let Ok(f)=std::fs::File::open(dir.join(format!("{name}.lrc"))) {
                if f.take(262144).read_to_string(&mut data).is_ok() {return parse_lrc(&data);}
            }
        }
    }
    Arc::default()
}

fn update_clock(session:Option<&MusicSession>,music:Option<&Media>) {
    let reading=(||{
        let m=music?;
        let t=session?.GetTimelineProperties().ok()?;
        let start=t.StartTime().ok()?.Duration;
        let end=t.EndTime().ok()?.Duration.saturating_sub(start)/10000;
        if end<=0 {return None;}
        let pos=(t.Position().ok()?.Duration.saturating_sub(start)/10000).clamp(0,end) as u64;
        let key=(m.source.clone(),m.artist.clone(),m.title.clone());
        let mut sample=Instant::now();
        let saved=CLOCK.lock().unwrap().as_ref().filter(|c|c.key==key).map(|c|{
            if c.playing && m.playing && c.pos==pos && c.end==end as u64 {sample=c.sample;}
            c.lines.clone()
        });
        Some(Clock{key,sample,pos,end:end as u64,playing:m.playing,
            lines:saved.unwrap_or_else(||local_lines(m))})
    })();
    let mut clock=CLOCK.lock().unwrap();
    if reading.is_none() && music.is_some_and(|m|clock.as_ref().is_some_and(|c|
        c.key.0==m.source && c.key.1==m.artist && c.key.2==m.title && c.playing==m.playing &&
        c.sample.elapsed()<Duration::from_secs(3))) {return}
    *clock=reading;
}

pub fn dock_times(m:&Media)->Option<(u64,u64)> {
    let guard=CLOCK.try_lock().ok()?;
    let c=guard.as_ref()?;
    if c.key.0!=m.source || c.key.1!=m.artist || c.key.2!=m.title || c.end==0 {return None;}
    let elapsed=if c.playing {c.sample.elapsed().as_millis() as u64}else{0};
    Some((c.pos.saturating_add(elapsed).min(c.end),c.end))
}

pub fn dock_progress(m:&Media)->Option<(f32,Lines,usize)> {
    let guard=CLOCK.try_lock().ok()?;
    let c=guard.as_ref()?;
    if c.key.0!=m.source || c.key.1!=m.artist || c.key.2!=m.title {return None;}
    let ms=(c.pos+if c.playing {c.sample.elapsed().as_millis() as u64}else{0}).min(c.end);
    Some((ms as f32/c.end as f32,c.lines.clone(),c.lines.partition_point(|l|l.0<=ms)))
}

#[test]
fn synced_lines_are_sorted_and_bounded() {
    let l=parse_lrc("[ar:test]\n[01:03.1][00:01.02]abc\n[00:62]bad\n[00:02.5]def");
    assert_eq!(l.iter().map(|v|v.0).collect::<Vec<_>>(),[1020,2500,63100]);
}

static CC_WANT:AtomicBool=AtomicBool::new(false);
pub fn control_song()->Option<Media>{
    if MEDIA_DOCKS.lock().unwrap().is_empty() && !MEDIA_WANT.load(Ordering::Relaxed) {
        CC_WANT.store(true,Ordering::Relaxed);
        ensure_media();kick_media();
    }
    DOCK_MEDIA.lock().unwrap().clone()
}

// One gap deadline, never extended by repeated empty metadata callbacks.
fn keep_last(since:&mut Option<Instant>,gap:bool,now:Instant)->bool{
    if !gap {*since=None;return false}
    now.saturating_duration_since(*since.get_or_insert(now))<Duration::from_millis(3200)
}
#[test]
fn media_gap_expires_and_resets(){
    let mut since=None;let t=Instant::now();
    assert!(keep_last(&mut since,true,t));
    assert!(keep_last(&mut since,true,t+Duration::from_secs(3)));
    assert!(!keep_last(&mut since,true,t+Duration::from_millis(3200)));
    assert!(!keep_last(&mut since,false,t+Duration::from_secs(4)));
    assert!(keep_last(&mut since,true,t+Duration::from_secs(5)));
}

fn media_worker() {
    com();
    let mut gap:Option<Instant>=None;
    let mut missing=0u8;
    let mut reader=likes::Reader::default();
    let mut watch:Option<Watch>=None;
    loop {
        let wanted=MEDIA_WANT.load(Ordering::Relaxed);
        let dock=!MEDIA_DOCKS.lock().unwrap().is_empty();
        let cc=CC_WANT.swap(false,Ordering::Relaxed);
        let mut retry=false;
        if (dock||wanted||cc) && !PAUSED.load(Ordering::Relaxed) {
            let prev=DOCK_MEDIA.lock().unwrap().clone();
            let fallback=prev.is_none() || gap.is_some_and(|t|t.elapsed()>=Duration::from_millis(3200));
            let mut session=None;
            let mut now=None;
            for candidate in crate::music::candidates(fallback) {
                if let Some(track)=read_media(&candidate,prev.as_ref(),missing==1 || missing==3) {
                    session=Some(candidate);
                    now=Some(track);
                    break;
                }
            }
            retry=keep_last(&mut gap,prev.is_some() && now.is_none(),Instant::now());
            if retry && cc {CC_WANT.store(true,Ordering::Relaxed);}
            if !retry {
                update_clock(session.as_ref(),now.as_ref());
                if let Some(m)=now.as_mut(){
                    crate::music::confirmed(&m.source);
                    if let Some(s)=&session {
                        if watch.as_ref().is_none_or(|old|old.0!=*s) {watch=Watch::new(s);}
                    }
                    if netease(&m.source){m.liked=reader.lookup(m);}
                    else {reader=likes::Reader::default();}
                }else{watch=None;reader=likes::Reader::default();}
                missing=if now.as_ref().is_some_and(|m|m.art.is_none()){
                    if same(&prev,&now){missing.saturating_add(1)}else{1}
                }else{0};
                if !same(&prev,&now) {
                    *DOCK_MEDIA.lock().unwrap()=now.clone();
                    DOCK_GEN.fetch_add(1,Ordering::Release);
                    for &id in MEDIA_DOCKS.lock().unwrap().iter() {
                        unsafe {let _=PostMessageW(HWND(id as *mut _),WM_WIDGET_DATA,WPARAM(0),LPARAM(0));}
                    }
                }
                if wanted && !same(&MEDIA.lock().unwrap(),&now) {
                    *MEDIA.lock().unwrap()=now;
                    MEDIA_GEN.fetch_add(1,Ordering::Release);
                    notify();
                }
            }
        }else{watch=None;missing=0;gap=None;}
        // With both subscriptions live we only need a slow safety poll during
        // genuine inactivity. Song, play/pause and heart events signal immediately.
        let observed=watch.as_ref().is_some_and(|w|w.2.is_some()) && !wanted && missing==0;
        let mut delay=if dock||wanted||cc {2}else{30};
        if observed {
            use windows::Win32::UI::Input::KeyboardAndMouse::{LASTINPUTINFO,GetLastInputInfo};
            let mut input=LASTINPUTINFO{cbSize:std::mem::size_of::<LASTINPUTINFO>() as u32,..Default::default()};
            unsafe {
                if GetLastInputInfo(&mut input).as_bool() &&
                    windows::Win32::System::SystemInformation::GetTickCount().wrapping_sub(input.dwTime)>12_000 {
                    delay=8;
                }
            }
        }
        // Debounce bursts without delaying the first callback while idle.
        if *MEDIA_KICK.0.lock().unwrap(){std::thread::sleep(Duration::from_millis(65));}
        let pending=MEDIA_KICK.0.lock().unwrap();
        let (mut pending,_)=MEDIA_KICK.1.wait_timeout_while(pending,if retry {Duration::from_millis(400)}else if missing>0 && missing<=3 {Duration::from_millis(600)}else{Duration::from_secs(delay)},|v|!*v).unwrap();
        *pending=false;
        drop(pending);
    }
}

/// The song playing now, and a number that changes with it. Asking with want = true starts the reader;
/// false lets it idle.
pub fn media(want: bool) -> (Option<Media>, u64) {
    let was=MEDIA_WANT.swap(want,Ordering::Relaxed);
    if want {ensure_media();if !was {kick_media();}}
    (MEDIA.lock().unwrap().clone(), MEDIA_GEN.load(Ordering::Relaxed))
}

/// 0 previous, 1 play / pause, 2 next.
pub fn media_cmd(which: u8) { music_cmd(which,MEDIA.lock().unwrap().as_ref()); }

pub fn netease(id:&str)->bool {
    let name=id.rsplit(['\\','/']).next().unwrap_or("").to_ascii_lowercase();
    matches!(name.strip_suffix(".exe").unwrap_or(&name),"cloudmusic"|"netease.cloudmusic")
        || ["netease.cloudmusic_","netease.163music_","cloudmusic!"].iter().any(|p|name.starts_with(p))
}

fn heart_ready(last:Option<Instant>,now:Instant)->bool {
    last.is_none_or(|t|now.saturating_duration_since(t)>=Duration::from_millis(1500))
}

// Check the bound session again on click: the Dock metadata can be one poll old.
pub fn toggle_heart(media:Option<&Media>) {
    static LAST:Mutex<Option<Instant>>=Mutex::new(None);
    let Some(m)=media.filter(|m|netease(&m.source)) else{return};
    let Ok(mut last)=LAST.lock() else{return};
    let now=Instant::now();
    if !heart_ready(*last,now){return}
    *last=Some(now);
    let (id,title,artist)=(m.source.clone(),m.title.clone(),m.artist.clone());
    std::thread::spawn(move || {
        com();
        let Some(s)=crate::fly_cc::music_session(Some(&id)) else{return};
        let Some(p)=s.TryGetMediaPropertiesAsync().ok().and_then(|op|crate::music::wait(op,600)) else{return};
        let (Ok(t),Ok(a))=(p.Title(),p.Artist()) else{return};
        if t.to_string()!=title || (!a.is_empty() && a.to_string()!=artist)
            || now.elapsed()>Duration::from_millis(750) {return}
        unsafe {
            use windows::Win32::UI::Input::KeyboardAndMouse::*;
            let l=VIRTUAL_KEY(b'L' as u16);
            if [VK_CONTROL,VK_MENU,VK_SHIFT,VK_LWIN,VK_RWIN,l].iter()
                .any(|k|GetAsyncKeyState(k.0 as i32)<0) {return}
            // Don't send the chord to the foreground app if the global binding is off.
            if RegisterHotKey(HWND::default(),42,MOD_CONTROL|MOD_ALT,l.0 as u32).is_ok(){
                let _=UnregisterHotKey(HWND::default(),42);
                return
            }
            if windows::Win32::Foundation::GetLastError().0!=1409 {return}
            let key=|vk,up:bool|INPUT{r#type:INPUT_KEYBOARD,Anonymous:INPUT_0{ki:KEYBDINPUT{
                wVk:vk,dwFlags:if up {KEYEVENTF_KEYUP}else{Default::default()},..Default::default()}}};
            let keys=[key(VK_CONTROL,false),key(VK_MENU,false),key(l,false),
                      key(l,true),key(VK_MENU,true),key(VK_CONTROL,true)];
            let n=SendInput(&keys,std::mem::size_of::<INPUT>() as i32);
            if n==6 {
                for _ in 0..3 {
                    std::thread::sleep(Duration::from_millis(550));
                    kick_media();
                }
            }
            if n>0 && n<6 {let _=SendInput(&keys[3..],std::mem::size_of::<INPUT>() as i32);}
        }
    });
}

#[test]
#[ignore="Requires NetEase playing and its global Like shortcut registered. Never sends keys."]
fn netease_binding_live() {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    com();
    let m=test_song().unwrap();
    assert!(netease(&m.source));
    let s=crate::fly_cc::music_session(Some(&m.source)).unwrap();
    assert_eq!(s.TryGetMediaPropertiesAsync().unwrap().get().unwrap().Title().unwrap().to_string(),m.title);
    unsafe {
        if RegisterHotKey(HWND::default(),42,MOD_CONTROL|MOD_ALT,b'L' as u32).is_ok(){
            let _=UnregisterHotKey(HWND::default(),42);
            panic!("shortcut unbound");
        }
        assert_eq!(windows::Win32::Foundation::GetLastError().0,1409);
    }
}

#[test]
fn heart_is_scoped_and_debounced(){
    assert!(netease(r"D:\Music\CloudMusic.exe"));
    for id in ["QQMusic.exe","browser.cloudmusic.exe","chrome.exe",""] {assert!(!netease(id));}
    let t=Instant::now();
    assert!(heart_ready(None,t));
    assert!(!heart_ready(Some(t),t+Duration::from_millis(1499)));
    assert!(heart_ready(Some(t),t+Duration::from_millis(1500)));
}

pub fn music_cmd(which:u8,media:Option<&Media>) {
    static BUSY:AtomicBool=AtomicBool::new(false);
    let Some(m)=media.filter(|m|m.can(which)) else{return};
    if BUSY.swap(true,Ordering::AcqRel){return}
    let id=m.source.clone();
    if std::thread::Builder::new().name("music-control".into()).spawn(move || {
        com();
        if let Some(s)=crate::music::select(Some(&id)) {
            let op=match which {
                0=>s.TrySkipPreviousAsync(),
                2=>s.TrySkipNextAsync(),
                _=>match s.GetPlaybackInfo() {
                    Ok(info) if info.Controls().and_then(|c|c.IsPlayPauseToggleEnabled()).ok()==Some(false)=>{
                        if info.PlaybackStatus().ok()==Some(windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                            {s.TryPauseAsync()}else{s.TryPlayAsync()}
                    }
                    _=>s.TryTogglePlayPauseAsync()
                }
            };
            if let Ok(op)=op{let _=crate::music::wait(op,900);}
        }
        BUSY.store(false,Ordering::Release);
        kick_media();
    }).is_err(){BUSY.store(false,Ordering::Release);}
}

// ------------------------------------------------------------------ weather

#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    pub place: String,
    pub temp: f64,
    /// WMO weather code
    pub code: u32,
    pub day: bool,
    pub dusk: f32,
    pub hi: f64,
    pub lo: f64,
    /// rain falling now, mm in the last 15 minutes
    pub precip: f64,
    pub wind_x: f32,
    /// the next hour (0..=23) in the coming 12 where rain is likely (chance >= 50%), with that chance
    pub rain_at: Option<(u32, u32)>,
}

/// The first hour after the current one in which rain is likely, from Open-Meteo's hourly forecast.
fn next_rain(f: &serde_json::Value) -> Option<(u32, u32)> {
    let hour_of = |s: &str| s.get(11..13).and_then(|h| h.parse::<u32>().ok());
    let now = f["current"]["time"].as_str()?;
    let (now_day, now_h) = (now.get(..10)?, hour_of(now)?);
    let h = &f["hourly"];
    let times = h["time"].as_array()?;
    for (i, t) in times.iter().enumerate() {
        let t = t.as_str()?;
        let later = t.get(..10)? > now_day || (t.get(..10)? == now_day && hour_of(t)? > now_h);
        if !later {
            continue;
        }
        let prob = h["precipitation_probability"][i].as_u64().unwrap_or(0) as u32;
        let code = h["weather_code"][i].as_u64().unwrap_or(0);
        let mm = h["precipitation"][i].as_f64().unwrap_or(0.0);
        if prob >= 50 && (code >= 51 || mm >= 0.2) {
            return Some((hour_of(t)?, prob));
        }
    }
    None
}

type WeatherEntry = (Instant, Result<Weather, String>);
static WEATHER: Mutex<Option<HashMap<String, WeatherEntry>>> = Mutex::new(None);
static WEATHER_BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());
static WEATHER_GEN: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub fn seed_rain() {
    let mut cache=WEATHER.lock().unwrap();
    for lang in ["zh","en"] {
        let wx=Weather { dusk: 0., place:"Rain probe".into(),temp:8.,code:61,day:true,hi:11.,lo:7.,
            precip:0.5,wind_x:0.15,rain_at:None};
        cache.get_or_insert_with(HashMap::new).insert(format!("{lang}:rain probe"),(Instant::now(),Ok(wx)));
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn fetch_weather(city: &str, lang: &str) -> Result<Weather, String> {
    let get = |host: &str, path: &str| -> Result<serde_json::Value, String> {
        let (status, body) = crate::claude_oauth::get(host, path, "Accept: application/json\r\n")?;
        if status != 200 {
            return Err(crate::i18n::fmt!("weather service answered {status}", "天气服务返回状态码 {status}"));
        }
        serde_json::from_str(&body).map_err(|_| "bad answer".to_string())
    };
    let g = get("geocoding-api.open-meteo.com", &format!("/v1/search?name={}&count=1&language={lang}&format=json", enc(city.trim())))?;
    let r = g["results"].get(0).ok_or("city not found")?;
    let (lat, lon) = (r["latitude"].as_f64().ok_or("city not found")?, r["longitude"].as_f64().ok_or("city not found")?);
    let place = r["name"].as_str().unwrap_or(city).to_string();
    let f = get(
        "api.open-meteo.com",
        &format!("/v1/forecast?latitude={lat:.3}&longitude={lon:.3}&current=temperature_2m,weather_code,is_day,precipitation,wind_speed_10m,wind_direction_10m&hourly=weather_code,precipitation_probability,precipitation&forecast_hours=13&daily=temperature_2m_max,temperature_2m_min,sunset&timezone=auto&forecast_days=1"),
    )?;
    let c = &f["current"];
    Ok(Weather {
        place,
        temp: c["temperature_2m"].as_f64().ok_or("no reading")?,
        code: c["weather_code"].as_u64().unwrap_or(0) as u32,
        dusk: dusk_light(c["time"].as_str(), f["daily"]["sunset"][0].as_str()),
        day: c["is_day"].as_u64().unwrap_or(1) == 1,
        hi: f["daily"]["temperature_2m_max"][0].as_f64().unwrap_or(f64::NAN),
        lo: f["daily"]["temperature_2m_min"][0].as_f64().unwrap_or(f64::NAN),
        precip: c["precipitation"].as_f64().unwrap_or(0.0),
        wind_x: crosswind(c["wind_speed_10m"].as_f64(),c["wind_direction_10m"].as_f64()),
        rain_at: next_rain(&f),
    })
}

// Both timestamps use the forecast city's timezone, including when travelling.
fn dusk_light(now: Option<&str>, sunset: Option<&str>) -> f32 {
    fn minute(t: &str) -> Option<i32> {
        let hour = t.get(11..13)?.parse::<i32>().ok()?;
        let min = t.get(14..16)?.parse::<i32>().ok()?;
        ((0..24).contains(&hour) && (0..60).contains(&min)).then_some(hour*60 + min)
    }
    let (Some(a),Some(b)) = (now,sunset) else { return 0. };
    if a.get(..10) != b.get(..10) { return 0.; }
    let (Some(a),Some(b)) = (minute(a),minute(b)) else { return 0. };
    let t = (1. - (a-b).abs() as f32 / 65.).max(0.);
    t*t*(3.-2.*t)
}

#[test]
fn dusk_uses_the_forecast_day() {
    let t = Some("2026-12-19T17:05");
    assert_eq!(dusk_light(t,t), 1.);
    assert_eq!(dusk_light(t,None), 0.);
    assert_eq!(dusk_light(Some("2026-12-18T17:05"),t), 0.);
    assert_eq!(dusk_light(Some("2026-12-19T13:05"),t), 0.);
    assert!(dusk_light(Some("2026-12-19T17:30"),t) > 0.5);
}

fn crosswind(speed: Option<f64>, from: Option<f64>) -> f32 {
    match (speed,from) {
        (Some(kmh),Some(angle)) => (-kmh*angle.to_radians().sin()/35.).clamp(-1.,1.) as f32,
        _ => 0.,
    }
}

#[test]
fn wind_from_the_west_moves_right() {
    assert_eq!(crosswind(Some(90.),Some(270.)),1.);
    assert_eq!(crosswind(Some(35.),Some(90.)),-1.);
    assert_eq!(crosswind(None,None),0.);
}

/// The last reading for a city (None while the first one is on its way), and a number that changes with any
/// reading. Asks again after 30 minutes, or 5 after a failure.
pub fn weather(city: &str) -> (Option<Result<Weather, String>>, u64) {
    let city = city.trim();
    let lang = if crate::i18n::lang() == crate::i18n::Lang::ZhCn { "zh" } else { "en" };
    let gen = WEATHER_GEN.load(Ordering::Relaxed);
    if city.is_empty() {
        return (None, gen);
    }
    let key = format!("{lang}:{}", city.to_lowercase());
    let cur = WEATHER.lock().unwrap().as_ref().and_then(|m| m.get(&key).cloned());
    let stale = cur.as_ref().is_none_or(|(at, r)| at.elapsed() > Duration::from_secs(if r.is_ok() { 1800 } else { 300 }));
    if stale && !PAUSED.load(Ordering::Relaxed) {
        let mut busy = WEATHER_BUSY.lock().unwrap();
        if !busy.contains(&key) {
            busy.push(key.clone());
            let city = city.to_string();
            let _ = std::thread::Builder::new().name("widget-weather".into()).spawn(move || {
                let r = fetch_weather(&city, lang);
                WEATHER.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.clone(), (Instant::now(), r));
                WEATHER_BUSY.lock().unwrap().retain(|k| *k != key);
                WEATHER_GEN.fetch_add(1, Ordering::Relaxed);
                notify();
            });
        }
    }
    (cur.map(|c| c.1), gen)
}

/// (label, kind of picture) for a WMO code. Pictures: 0 sun, 1 sun behind a cloud, 2 cloud, 3 fog, 4 rain,
/// 5 snow, 6 thunder.
pub fn describe(code: u32) -> (&'static str, u8) {
    match code {
        0 => ("Clear", 0),
        1 => ("Mostly Clear", 1),
        2 => ("Partly Cloudy", 1),
        3 => ("Cloudy", 2),
        45 | 48 => ("Fog", 3),
        51 => ("Light Drizzle", 4),
        53 | 55 => ("Drizzle", 4),
        56 | 57 => ("Freezing Drizzle", 4),
        61 => ("Light Rain", 4),
        63 => ("Rain", 4),
        65 => ("Heavy Rain", 4),
        66 | 67 => ("Freezing Rain", 4),
        71..=77 => ("Snow", 5),
        80 => ("Light Showers", 4),
        81 => ("Showers", 4),
        82 => ("Heavy Showers", 4),
        85 | 86 => ("Snow Showers", 5),
        95..=99 => ("Thunderstorm", 6),
        _ => ("Cloudy", 2),
    }
}

// ------------------------------------------------------------------ notes and tasks

pub fn notes_path() -> String {
    format!("{}\\notes.txt", crate::config::dir())
}

pub fn tasks_path() -> String {
    format!("{}\\tasks.txt", crate::config::dir())
}

fn mtime(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

type FileCache = Mutex<Option<(Option<SystemTime>, Arc<String>)>>;
static NOTES: FileCache = Mutex::new(None);
static TASKS: FileCache = Mutex::new(None);

fn cached(cache: &FileCache, path: &str) -> (Arc<String>, u64) {
    let t = mtime(path);
    let mut c = cache.lock().unwrap();
    if c.as_ref().is_none_or(|(at, _)| *at != t) {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        *c = Some((t, Arc::new(text.trim_start_matches('\u{feff}').to_string())));
    }
    let (at, text) = c.as_ref().unwrap();
    let stamp = at.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    (text.clone(), stamp)
}

/// The note's text, and a number that changes when the file does.
pub fn notes() -> (Arc<String>, u64) {
    cached(&NOTES, &notes_path())
}

pub(crate) fn write_file(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), seq));
    let mut file = std::fs::File::create_new(&tmp)?;
    let result = file.write_all(data).and_then(|_| file.flush());
    drop(file);
    let result = result.and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() { let _ = std::fs::remove_file(tmp); }
    result
}

pub fn tasks_header() -> &'static str {
    if crate::i18n::lang() == crate::i18n::Lang::ZhCn {
        return "# 每行填写一项任务。可在桌面小组件中勾选完成，每天早晨会自动取消勾选。\r\n";
    }
    "# One task per line. Tick them on the desktop widget; MacDock unticks them every morning.\r\n"
}

/// One task line: "[x] Walk" is done, "[ ] Walk", "- Walk" and "Walk" are not; empty and "#" lines are not tasks.
fn parse_task(line: &str) -> Option<(bool, &str)> {
    let l = line.trim();
    if l.is_empty() || l.starts_with('#') {
        return None;
    }
    let l = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).unwrap_or(l).trim_start();
    for (p, done) in [("[x]", true), ("[X]", true), ("[ ]", false), ("[]", false)] {
        if let Some(rest) = l.strip_prefix(p) {
            return Some((done, rest.trim()));
        }
    }
    Some((false, l))
}

pub fn parse_tasks(text: &str) -> Vec<(bool, String)> {
    text.lines().filter_map(parse_task).map(|(d, t)| (d, t.to_string())).collect()
}

/// The same file with task number i ticked or unticked (every task when i is None, to done).
pub fn set_task(text: &str, i: Option<usize>, done: bool) -> String {
    let mut n = 0;
    let mut out = String::new();
    for line in text.lines() {
        match parse_task(line) {
            Some((_, t)) => {
                if i.is_none_or(|i| i == n) {
                    out.push_str(&format!("[{}] {t}", if done { 'x' } else { ' ' }));
                } else {
                    out.push_str(line);
                }
                n += 1;
            }
            None => out.push_str(line),
        }
        out.push_str("\r\n");
    }
    out
}

fn local_day(t: SystemTime) -> Option<(u16, u16, u16)> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let d = t.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let ft100 = d.as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: ft100 as u32, dwHighDateTime: (ft100 >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some((local.wYear, local.wMonth, local.wDay))
}

/// The tasks, unticked first thing each day (the file last written on an earlier day with ticks in it).
pub fn tasks() -> (Vec<(bool, String)>, u64) {
    let path = tasks_path();
    let (text, stamp) = cached(&TASKS, &path);
    let list = parse_tasks(&text);
    if list.iter().any(|t| t.0) {
        let today = local_day(SystemTime::now());
        if mtime(&path).and_then(local_day).is_some_and(|d| Some(d) != today) {
            // On a read-only file or a clock change, unbounded recursion used to
            // overflow the stack. Make one attempt, then show the file on disk.
            if write_file(std::path::Path::new(&path),set_task(&text,None,false).as_bytes()).is_ok() {
                let (updated,stamp)=cached(&TASKS,&path);
                return (parse_tasks(&updated),stamp);
            }
        }
    }
    (list, stamp)
}

pub fn toggle_task(i: usize) {
    let path = tasks_path();
    let (text, _) = cached(&TASKS, &path);
    let Some(done) = parse_tasks(&text).get(i).map(|t| t.0) else { return };
    if write_file(std::path::Path::new(&path),set_task(&text,Some(i),!done).as_bytes()).is_ok() {
        notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_parse_and_tick() {
        let text = "# header\r\n[x] Walk\r\n- Read\r\n\r\n[ ] Code\r\nStretch";
        let t = parse_tasks(text);
        assert_eq!(t, vec![(true, "Walk".into()), (false, "Read".into()), (false, "Code".into()), (false, "Stretch".into())]);
        let ticked = set_task(text, Some(1), true);
        assert_eq!(parse_tasks(&ticked)[1], (true, "Read".to_string()));
        assert!(ticked.starts_with("# header\r\n[x] Walk\r\n[x] Read\r\n\r\n[ ] Code"));
        let cleared = set_task(&ticked, None, false);
        assert!(parse_tasks(&cleared).iter().all(|t| !t.0));
    }

    #[test]
    fn weather_codes_and_urls() {
        assert_eq!(describe(0).1, 0);
        assert_eq!(describe(63).0, "Rain");
        assert_eq!(describe(96).1, 6);
        assert_eq!(enc("New York"), "New%20York");
        assert_eq!(enc("São"), "S%C3%A3o");
    }

    /// Live check against Open-Meteo (cargo test weather_live -- --ignored --nocapture).
    #[test]
    #[ignore]
    fn weather_live() {
        let w = fetch_weather("Tangerang", "en").unwrap();
        println!("{w:?}");
        assert!(w.temp > -60.0 && w.temp < 60.0);
    }
}

#[test]
#[ignore="Read only: samples the current Windows media session for 15 seconds"]
fn stable_player_live() {
    com();
    let start=Instant::now();
    let mut prev=None;
    let mut gap=None;
    let (mut polls,mut hits,mut drops,mut covers)=(0,0,0,0);
    while start.elapsed()<Duration::from_secs(15){
        let session=crate::music::select(None);
        let next=session.as_ref().and_then(|s|read_media(s,prev.as_ref(),true));
        polls+=1;
        hits+=next.is_some() as usize;
        covers+=next.as_ref().is_some_and(|m|m.art.is_some()) as usize;
        if !keep_last(&mut gap,prev.is_some() && next.is_none(),Instant::now()) {
            drops+=(prev.is_some() && next.is_none()) as usize;
            prev=next;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    println!("polls={polls}, valid={hits}, covers={covers}, visible_losses={drops}");
    assert!(hits>0 && drops==0);
}
