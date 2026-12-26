//! Control Center (port of ControlCenter.cs): connectivity, appearance, power mode, display, sound and now playing.

use std::sync::{Arc, Mutex};

use crate::widget_data::Media;
#[cfg(test)]
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;
pub(crate) use crate::music::select as music_session;

use crate::fly_wifi::{self, spawn};
use crate::flyout::{white, Cmd, Content, Ui, ACCENT4};
use crate::menubar::net;
use crate::sysctl;

const OFF: (u8, u8, u8, u8) = (255, 255, 255, 0x30);

const ID_WIFI_DOT: u32 = 1;
const ID_WIFI_TEXT: u32 = 2;
const ID_BT_DOT: u32 = 3;
const ID_BT_TEXT: u32 = 4;
const ID_DARK: u32 = 5;
const ID_POWER_DOT: u32 = 6;
const ID_POWER_TEXT: u32 = 7;
const ID_BRIGHT: u32 = 8;
const ID_VOL: u32 = 9;
const ID_PREV: u32 = 10;
const ID_PLAY: u32 = 11;
const ID_NEXT: u32 = 12;
const ID_DISPLAY_TEXT: u32 = 13;
const ID_SOUND_TEXT: u32 = 14;
const ID_SAVER_DOT: u32 = 15;
const ID_SAVER_TEXT: u32 = 16;
const ID_MIXER: u32 = 17;
const ID_NOTIFICATIONS: u32 = 18;
const ID_OVERVIEW: u32 = 19;
const ID_MIC:u32=23;
const ID_ENERGY:u32=24;
const ID_STAGE: u32 = 22;
const ID_BACK: u32 = 20;
const ID_FOOTER: u32 = 21;
/// detail pages: power modes, output devices, monitor sliders, paired Bluetooth devices
const ID_PM: u32 = 30;
const ID_OUT: u32 = 40;
const ID_MON: u32 = 60;
const ID_BT_DEV: u32 = 100;
const MAX_ROWS: usize = 16;

/// The panel shows one page at a time; a tile's text opens its page, the chevron comes back (macOS).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Main,
    Bluetooth,
    Power,
    Display,
    Sound,
}


/// what the slow reads said last time (Energy Saver ~90 ms, the Wi-Fi name ~30 ms), shown while they run again
static LAST_SAVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LAST_WIFI: Mutex<String> = Mutex::new(String::new());

#[cfg(test)]
use crate::music::known as player;
#[test]
fn dock_player_excludes_browser_sessions() {
    for id in ["chrome.exe","msedge.exe","firefox.exe","Chrome.123.Music","browser.cloudmusic.exe","", "Mozilla.Firefox_abc!spotify"] {
        assert!(!player(id));
    }
    for id in ["cloudmusic.exe",r"D:\Music\cloudmusic.exe","QQMusic.exe","SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"] {
        assert!(player(id));
    }
}

#[cfg(test)]
#[test]
#[ignore]
fn dock_player_probe() {
    unsafe {let _=windows::Win32::System::Com::CoInitializeEx(None,windows::Win32::System::Com::COINIT_MULTITHREADED);}
    let m=Manager::RequestAsync().unwrap().get().unwrap();
    let list=m.GetSessions().unwrap();
    println!("sessions {}",list.Size().unwrap());
    for i in 0..list.Size().unwrap(){
        let s=list.GetAt(i).unwrap();
        println!("source={:?}",s.SourceAppUserModelId());
    }
    println!("native music selected={}",music_session(None).is_some());
}

#[derive(Default)]
struct State {
    mic:Option<f32>,
    input_revision:u64,
    devices:Vec<crate::wireless::Device>,
    sampling:bool,
    paired_at: Option<std::time::Instant>,
    output_change: OutputChange,
    pc:Option<String>,
    revisions: [u64;2],
    polling: [bool;2],
    wifi_on: Option<bool>,
    wifi_sub: String,
    bt: Option<bool>, // None = no radio
    bt_looked: bool,
    brightness: Option<f32>,
    volume: Option<f32>,
    media: Option<Media>,
    /// Energy Saver holding the power mode, once read on the worker
    saver: Option<bool>,
    /// Energy Saver's own on/off switch as Windows reports it; None on a machine without one (no tile)
    saver_tile: Option<bool>,
    /// external monitors with DDC/CI brightness (None: not read yet)
    monitors: Option<Vec<sysctl::Monitor>>,
    /// playback devices, read when the Sound page opens
    outputs: Option<Vec<sysctl::AudioOut>>,
    /// paired Bluetooth devices, read when the Bluetooth page opens
    bt_devs: Option<Vec<sysctl::BtDevice>>,
}

// Serialize endpoint changes and discard snapshots taken before or during a switch.
#[derive(Default)]
struct OutputChange {
    revision: u64,
    pending: Option<String>,
    running: bool,
}

impl OutputChange {
    fn enqueue(&mut self, id: String) -> bool {
        self.revision += 1;
        self.pending = Some(id);
        !std::mem::replace(&mut self.running, true)
    }

    fn snapshot(&self) -> Option<u64> {
        (!self.running).then_some(self.revision)
    }

    fn accepts(&self, token: Option<u64>) -> bool {
        token.is_some() && token == self.snapshot()
    }
}

/// (pending value, worker running)
type Job<T> = Arc<Mutex<(Option<T>, bool)>>;

pub struct ControlCenter {
    offer:bool,
    transition:Option<(std::time::Instant,f32)>,
    mic_job: Job<f32>,
    hwnd: isize,
    st: Arc<Mutex<State>>,
    dark: bool,
    power: usize,
    /// Energy Saver holds the system at Efficiency over `power`
    saver: bool,
    /// slider values while dragging (the worker's reads must not fight the mouse)
    drag: Option<(u32, f32)>,
    lift: Option<(u32, std::time::Instant, f32, bool)>,
    hovered: Option<u32>,
    wheel_delta: i32,
    bright_job: Job<u8>,
    vol_job: Job<f32>,
    mon_job: Job<(usize, u8)>,
    page: Page,
}

fn wifi_sub(on: Option<bool>) -> String {
    if on.is_none() { return crate::i18n::t("Unavailable").into(); }
    if on == Some(false) {
        return crate::i18n::t("Off").into();
    }
    match net::current() {
        Some((ssid, _)) => ssid,
        None if net::wired() => crate::i18n::t("Not connected · Ethernet").into(),
        None => crate::i18n::t("Not connected").into(),
    }
}

fn read_media(st:&Mutex<State>){
    let current=crate::widget_data::control_song();
    st.lock().unwrap().media=current;
}

impl ControlCenter {
    pub fn new() -> ControlCenter {
        // only cheap reads here: the panel opens at once and the worker fills in the rest
        let st = State { wifi_on: None, wifi_sub: LAST_WIFI.lock().unwrap().clone(), bt: None, ..Default::default() };
        ControlCenter {
            offer:false,transition:None,mic_job:Arc::new(Mutex::new((None,false))),hwnd: 0, st: Arc::new(Mutex::new(st)), dark: sysctl::dark(), power: sysctl::power_mode(),
            saver: LAST_SAVER.load(std::sync::atomic::Ordering::Relaxed), drag: None, lift: None,
            hovered: None, wheel_delta: 0,
            bright_job: Arc::new(Mutex::new((None, false))), vol_job: Arc::new(Mutex::new((None, false))),
            mon_job: Arc::new(Mutex::new((None, false))), page: Page::Main,
        }
    }

    fn work(&self, f: impl FnOnce(&Mutex<State>) + Send + 'static) {
        let st = self.st.clone();
        spawn(self.hwnd, move || f(&st));
    }

    /// Latest-value-wins setter: one worker drains the slot so a fast drag never queues a backlog.
    fn push_job<T: Send + 'static + Copy>(&self, slot: &Job<T>, v: T, apply: fn(T)) {
        let start = {
            let mut s = slot.lock().unwrap();
            s.0 = Some(v);
            !std::mem::replace(&mut s.1, true)
        };
        if start {
            let slot = slot.clone();
            std::thread::spawn(move || {
                let _com=fly_wifi::mta();
                loop {
                    let next = {
                        let mut s = slot.lock().unwrap();
                        let n = s.0.take();
                        if n.is_none() {
                            s.1 = false;
                        }
                        n
                    };
                    match next {
                        Some(v) => apply(v),
                        None => break,
                    }
                }
            });
        }
    }

    fn slider_value(&self, id: u32, fx: f32, w: f32) -> f32 {
        let _ = id;
        ((fx * w - TRACK_INSET - THUMB) / (w - TRACK_INSET - 2.*THUMB).max(1.)).clamp(0.,1.)
    }

    fn elevation(&self,id:u32)->f32 {
        let Some((active,start,from,down))=self.lift else{return 0.};
        if active!=id {return 0.}
        let t=if crate::flyout::motion(){start.elapsed().as_secs_f32()}else{1.};
        let target=if down {1.}else{0.};
        if t>=0.21 {return target}
        target+(from-target)*(-26.*t).exp()*(29.*t).cos()
    }

    fn set_slider(&mut self, id: u32, v: f32) {
        if self.drag==Some((id,v)) {return;}
        {
            let mut st=self.st.lock().unwrap();
            if id==ID_BRIGHT && st.brightness.is_none() && (st.polling[0] || st.monitors.as_ref().is_none_or(Vec::is_empty)) {return;}
            if id != ID_MIC { st.revisions[usize::from(id==ID_VOL)] += 1; }
        }
        self.drag = Some((id, v));
        let pct = (v * 100.0).round() as u8;
        if id==ID_MIC {
            {let mut s=self.st.lock().unwrap();s.mic=Some(v);s.input_revision+=1;}
            self.push_job(&self.mic_job.clone(),v,sysctl::set_microphone);
        } else if id == ID_VOL {
            self.st.lock().unwrap().volume = Some(v);
            self.push_job(&self.vol_job.clone(), v, sysctl::set_volume);
        } else if id >= ID_MON && id < ID_MON + MAX_ROWS as u32 {
            let i = (id - ID_MON) as usize;
            if let Some(m) = self.st.lock().unwrap().monitors.as_mut().and_then(|m| m.get_mut(i)) {
                m.level = pct;
            }
            self.push_job(&self.mon_job.clone(), (i, pct), sysctl::set_monitor_brightness);
        } else {
            let mut st = self.st.lock().unwrap();
            if st.brightness.is_some() {
                st.brightness = Some(v);
                drop(st);
                self.push_job(&self.bright_job.clone(), pct, sysctl::set_brightness);
            } else {
                // a desktop: the Display tile drives every external monitor together
                for m in st.monitors.iter_mut().flatten() {
                    m.level = pct;
                }
                drop(st);
                self.push_job(&self.mon_job.clone(), (usize::MAX, pct), sysctl::set_monitor_brightness);
            }
        }
    }

    // Do not let a slow read block the renderer or overwrite a newer user gesture.
    fn sample_level(&self, volume:bool) {
        let i=usize::from(volume);
        if self.drag.is_some() || (if volume {self.vol_job.lock().unwrap().1} else {self.bright_job.lock().unwrap().1}) {return;}
        let rev={
            let mut s=self.st.lock().unwrap();
            if (volume && s.output_change.running) || s.polling[i] || (!volume && s.brightness.is_none() && s.monitors.is_some()) {return;}
            s.polling[i]=true;
            s.revisions[i]
        };
        self.work(move |st| {
            let value=if volume {sysctl::volume()} else {sysctl::brightness().map(|v|v as f32/100.)};
            let mut s=st.lock().unwrap();
            s.polling[i]=false;
            if rev==s.revisions[i] && value.is_some() {
                if volume {s.volume=value;} else {s.brightness=value;}
            }
        });
    }

    fn sample_devices(&self) {
        if self.drag.is_some() {return;}
        let (rev, output)={
            let mut s=self.st.lock().unwrap();
            if std::mem::replace(&mut s.sampling,true){return;}
            (s.input_revision, s.output_change.snapshot())
        };
        let input=matches!(self.page, Page::Main | Page::Sound) && !self.mic_job.lock().unwrap().1;
        let check_paired = self.page == Page::Main && {
            let s = self.st.lock().unwrap();
            s.bt == Some(true) && s.paired_at.is_none_or(|t| t.elapsed().as_secs() >= 12)
        };
        self.work(move |state|{
            use windows::Win32::System::Power::{GetSystemPowerStatus,SYSTEM_POWER_STATUS};
            let mut p=SYSTEM_POWER_STATUS::default();
            let pc=if unsafe{GetSystemPowerStatus(&mut p)}.is_ok() && p.BatteryLifePercent<=100 && p.BatteryFlag&128==0 {
                let time=if p.ACLineStatus==0 && p.BatteryLifeTime<u32::MAX && p.BatteryLifeTime>0{
                    format!("  {}:{:02}",p.BatteryLifeTime/3600,(p.BatteryLifeTime/60)%60)
                }else{String::new()};
                Some(format!("PC  {}%{}{}",p.BatteryLifePercent,if p.ACLineStatus==1{" +"}else{""},time))
            }else{None};
            let outs=output.map(|_| sysctl::audio_outputs());
            let mic=if input {sysctl::microphone()}else{None};
            let mut devs=crate::wireless::devices().0;
            devs.retain(|d|!d.id.starts_with("bt:") && !d.asleep);
            for d in crate::wireless::bluetooth(){
                if !devs.iter().any(|x|x.id==d.id || x.name==d.name){devs.push(d);}
            }
            let paired = check_paired.then(sysctl::bt_paired);
            let mut s=state.lock().unwrap();
            if let Some(list) = paired {
                s.bt_devs = Some(list);
                s.paired_at = Some(std::time::Instant::now());
            }
            if input && s.input_revision==rev{s.mic=mic;}
            if s.output_change.accepts(output) { s.outputs = outs; }
            s.devices=devs;s.pc=pc;s.sampling=false;
        });
    }

    fn refresh(&self) {
        self.sample_level(true);
        self.sample_level(false);
        read_media(&self.st);
    }

    fn is_slider(id: u32) -> bool {
        id==ID_MIC || id == ID_BRIGHT || id == ID_VOL || (ID_MON..ID_MON + MAX_ROWS as u32).contains(&id)
    }

    fn open_page(&mut self, p: Page) {
        if self.page!=p && crate::flyout::motion(){
            self.transition=Some((std::time::Instant::now(),if p==Page::Main{-1.}else{1.}));
        }
        self.page = p;
        self.hover(None);
        match p {
            Page::Sound => self.work(|st| {
                let (rev, output) = {
                    let s = st.lock().unwrap();
                    (s.input_revision, s.output_change.snapshot())
                };
                let mic=sysctl::microphone();
                let outs = output.map(|_| sysctl::audio_outputs());
                let mut s = st.lock().unwrap();
                if s.input_revision==rev{s.mic=mic;}
                if s.output_change.accepts(output) { s.outputs = outs; }
            }),
            Page::Bluetooth => self.work(|st| {
                let devs = sysctl::bt_paired();
                st.lock().unwrap().bt_devs = Some(devs);
            }),
            Page::Display => self.work(|st| {
                let mons = sysctl::monitors();
                st.lock().unwrap().monitors = Some(mons);
            }),
            Page::Power | Page::Main => {}
        }
    }

    fn media_cmd(&self, id: u32) {
        let state=self.st.lock().unwrap();
        crate::widget_data::music_cmd(match id { ID_PREV=>0,ID_NEXT=>2,_=>1 },state.media.as_ref());
    }
}

const PANEL_W: f32 = 368.;
const PAD: f32 = 12.;
const SLIDER_W: f32 = PANEL_W - 2. * (crate::flyout::MARGIN + PAD + 10.);
const TRACK_INSET: f32 = 0.;
const THUMB: f32 = 13.;

impl Content for ControlCenter {
    fn width(&self) -> f32 {
        PANEL_W
    }
    fn padding(&self) -> (f32, f32) {
        (PAD, PAD)
    }
    fn period_ms(&self) -> u32 {
        2000
    }
    fn opened(&mut self, hwnd: isize) {
        self.offer=crate::support::offer();
        self.hwnd = hwnd;
        self.refresh();
        self.sample_devices();
        self.work(|st| {
            let on = fly_wifi::is_on();
            let sub = wifi_sub(on);
            *LAST_WIFI.lock().unwrap() = sub.clone();
            {
                let mut s = st.lock().unwrap();
                s.wifi_on = on;
                s.wifi_sub = sub;
            }
            let saver = sysctl::power_saver();
            LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
            let tile = sysctl::energy_saver_on();
            {
                let mut s = st.lock().unwrap();
                s.saver = Some(saver);
                s.saver_tile = tile;
            }
            let bt = sysctl::bluetooth().map(|r| r.State().is_ok_and(|x| x == windows::Devices::Radios::RadioState::On));
            {
                let mut s = st.lock().unwrap();
                s.bt = bt;
                s.bt_looked = true;
            }
        });
        self.work(|st| {
            let mons = sysctl::monitors();
            st.lock().unwrap().monitors = Some(mons);
        });
    }
    fn tick(&mut self) {
        self.sample_devices();
        match self.page {
            // a device connecting or dropping shows within a couple of seconds
            Page::Bluetooth => self.work(|st| {
                let devs = sysctl::bt_paired();
                st.lock().unwrap().bt_devs = Some(devs);
            }),
            _ => self.refresh(),
        }
    }
    fn escape(&mut self)->Cmd {
        if self.page==Page::Main {return Cmd::Close;}
        self.open_page(Page::Main);
        self.hover(None);
        Cmd::None
    }

    fn hover(&mut self,id:Option<u32>) {
        if id!=self.hovered {self.wheel_delta=0;}
        self.hovered=id;
    }

    fn wheel(&mut self,delta:i32) {
        let Some(id)=self.hovered.filter(|&id|Self::is_slider(id)) else{return};
        if self.drag.is_some() {return;}
        let value={
            let s=self.st.lock().unwrap();
            let monitor=|i:usize|s.monitors.as_ref()?.get(i).map(|m|m.level as f32/100.);
            match id {
                ID_MIC=>s.mic,
                ID_VOL=>s.volume,
                ID_BRIGHT=>s.brightness.or_else(||monitor(0)),
                _=>monitor((id-ID_MON) as usize),
            }
        };
        let Some(v)=value else{return};
        self.wheel_delta=self.wheel_delta.saturating_add(delta);
        let steps=self.wheel_delta/120;
        self.wheel_delta%=120;
        if steps!=0 {
            let next=(v+steps as f32*0.02).clamp(0.,1.);
            if next!=v {
                self.set_slider(id,next);
                self.drag=None;
                self.lift=Some((id,std::time::Instant::now(),0.65,false));
            }
        }
    }

    fn animating(&self)->bool {
        self.transition.is_some_and(|(start,_)|start.elapsed().as_millis()<200) || crate::flyout::motion() && self.lift.is_some_and(|(_,start,_,_)|start.elapsed().as_millis()<210)
    }

    fn press(&mut self, id: u32, fx: f32) {
        if Self::is_slider(id) {
            self.lift=Some((id,std::time::Instant::now(),self.elevation(id),true));
        }
        if Self::is_slider(id) {
            let v = self.slider_value(id, fx, SLIDER_W);
            self.set_slider(id, v);
        }
    }
    fn drag(&mut self, id: u32, fx: f32) {
        if Self::is_slider(id) {
            let v = self.slider_value(id, fx, SLIDER_W);
            self.set_slider(id, v);
        }
    }
    fn release(&mut self, id: u32, fx: f32) {
        if Self::is_slider(id) {
            let v=self.slider_value(id,fx,SLIDER_W);
            if self.drag!=Some((id,v)) {self.set_slider(id,v);}
            self.lift=Some((id,std::time::Instant::now(),self.elevation(id),false));
        }
        self.drag = None;
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        if self.offer && matches!(id,8101|8102){self.offer=false;if id==8101{crate::support::open();}return Cmd::None;}
        match id {
            ID_WIFI_DOT => {
                let on = {
                    let mut s = self.st.lock().unwrap();
                    let Some(current) = s.wifi_on.take() else { return Cmd::None };
                    s.wifi_sub = crate::i18n::t("Checking Wi-Fi…").into();
                    !current
                };
                self.work(move |st| {
                    if fly_wifi::set_on(on) {
                        std::thread::sleep(std::time::Duration::from_millis(if on { 1500 } else { 200 }));
                    }
                    let actual = fly_wifi::is_on();
                    let sub = if actual.is_some() && actual != Some(on) {
                        crate::i18n::t("Windows could not change Wi-Fi state").into()
                    } else { wifi_sub(actual) };
                    let mut s = st.lock().unwrap();
                    s.wifi_on = actual;
                    s.wifi_sub = sub;
                });
            }
            ID_WIFI_TEXT => return Cmd::OpenWifi,
            ID_BT_DOT => {
                let on = {
                    let mut s = self.st.lock().unwrap();
                    let Some(b) = s.bt else { return Cmd::None };
                    s.bt = Some(!b);
                    !b
                };
                let page = self.page == Page::Bluetooth;
                self.work(move |st| {
                    if let Some(r) = sysctl::bluetooth() {
                        sysctl::set_radio(&r, on);
                    }
                    if page && on {
                        // paired devices reconnect a moment after the radio comes up
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        let devs = sysctl::bt_paired();
                        st.lock().unwrap().bt_devs = Some(devs);
                    }
                });
            }
            ID_BT_TEXT => self.open_page(Page::Bluetooth),
            ID_POWER_TEXT => self.open_page(Page::Power),
            ID_DISPLAY_TEXT => self.open_page(Page::Display),
            ID_SOUND_TEXT => self.open_page(Page::Sound),
            ID_OVERVIEW => return Cmd::Overview,
            ID_STAGE => return Cmd::Stage,
            ID_MIXER => return Cmd::Launch("ms-settings:apps-volume".into()),
            ID_NOTIFICATIONS => return Cmd::Launch("ms-settings:notifications".into()),
            ID_BACK => self.open_page(Page::Main),
            ID_ENERGY=>self.open_page(Page::Power),
            ID_FOOTER => {
                return Cmd::Launch(
                    match self.page {
                        Page::Bluetooth => "ms-settings:bluetooth",
                        Page::Power => "ms-settings:powersleep",
                        Page::Display => "ms-settings:display",
                        _ => "ms-settings:sound",
                    }
                    .into(),
                )
            }
            id if (ID_PM..ID_PM + 3).contains(&id) => {
                sysctl::set_power_mode((id - ID_PM) as usize);
                self.power = sysctl::power_mode();
                self.work(|st| {
                    let saver = sysctl::power_saver();
                    LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
                    st.lock().unwrap().saver = Some(saver);
                });
            }
            id if (ID_OUT..ID_OUT + MAX_ROWS as u32).contains(&id) => {
                let i = (id - ID_OUT) as usize;
                {
                    let mut s = self.st.lock().unwrap();
                    let Some(outs) = s.outputs.as_mut() else { return Cmd::None };
                    let Some(t) = outs.get(i).map(|o| o.id.clone()) else { return Cmd::None };
                    // tick it at once; the worker reads back what Windows actually did
                    for (j, o) in outs.iter_mut().enumerate() {
                        o.default = j == i;
                    }
                    s.revisions[1] += 1;
                    if !s.output_change.enqueue(t) { return Cmd::None; }
                }
                self.work(move |st| loop {
                    let (target, volume_revision) = {
                        let mut s = st.lock().unwrap();
                        (s.output_change.pending.take().unwrap(), s.revisions[1])
                    };
                    sysctl::set_audio_output(&target);
                    let outs = sysctl::audio_outputs();
                    let vol = sysctl::volume();
                    let mut s = st.lock().unwrap();
                    if s.output_change.pending.is_some() { continue; }
                    s.output_change.running = false;
                    s.outputs = Some(outs);
                    if s.revisions[1] == volume_revision { s.volume = vol; }
                    break;
                });
            }
            // connecting goes through Windows for now: the row opens the Bluetooth page of Settings
            id if (ID_BT_DEV..ID_BT_DEV + MAX_ROWS as u32).contains(&id) => return Cmd::Launch("ms-settings:bluetooth".into()),
            ID_DARK => {
                self.dark = !self.dark;
                let d = self.dark;
                std::thread::spawn(move || sysctl::set_dark(d));
            }
            ID_POWER_DOT => {
                self.power = (sysctl::power_mode() + 1) % 3;
                sysctl::set_power_mode(self.power);
                self.power = sysctl::power_mode();
                self.work(|st| {
                    let saver = sysctl::power_saver();
                    LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
                    st.lock().unwrap().saver = Some(saver);
                });
            }
            // Windows has no supported call that switches Energy Saver on or off, so the tile opens its page
            ID_SAVER_DOT | ID_SAVER_TEXT => return Cmd::Launch("ms-settings:batterysaver".into()),
            ID_PREV | ID_PLAY | ID_NEXT => self.media_cmd(id),
            _ => {}
        }
        Cmd::None
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let arc = self.st.clone();
        let st = arc.lock().unwrap();
        if let Some((start,dir))=self.transition{
            let tail=(1.-start.elapsed().as_secs_f32()/0.20).max(0.).powi(3);
            ui.flow_offset(12.*dir*tail);
        }
        match self.page {
            Page::Main => self.draw_main(ui, &st),
            Page::Power => self.draw_power(ui, &st),
            Page::Sound => self.draw_sound(ui, &st),
            Page::Display => self.draw_display(ui, &st),
            Page::Bluetooth => self.draw_bluetooth(ui, &st),
        }
    }
}

impl ControlCenter {
    fn draw_main(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let zh=crate::i18n::lang()==crate::i18n::Lang::ZhCn;
        let col=w*0.5;
        let state=|on| crate::i18n::t(if on {"On"} else {"Off"});
        let wifi=if st.wifi_sub==crate::i18n::t("Not connected · Ethernet") {
            if zh {"有线网络"} else {"Ethernet"}
        } else {&st.wifi_sub};
        let bt=st.bt.map(state).unwrap_or(if st.bt_looked {crate::i18n::t("Unavailable")} else {"…"});
        toggle(ui,0.,0.,col-4.,'\u{E701}',"Wi-Fi",wifi,st.wifi_on==Some(true),ID_WIFI_DOT,ID_WIFI_TEXT);
        toggle(ui,col+4.,0.,col-4.,'\u{E702}',crate::i18n::t("Bluetooth"),bt,st.bt==Some(true),ID_BT_DOT,ID_BT_TEXT);
        toggle(ui,0.,65.,col-4.,'\u{E708}',crate::i18n::t("Dark Mode"),state(self.dark),self.dark,ID_DARK,ID_DARK);
        let saver=st.saver.unwrap_or(self.saver);
        let mode=crate::i18n::t(if saver {"Saver"} else {sysctl::POWER_MODES[self.power].0});
        toggle(ui,col+4.,65.,col-4.,'\u{E945}',crate::i18n::t("Power Mode"),mode,self.power!=1||saver,ID_POWER_DOT,ID_POWER_TEXT);
        let mut y=130.;
        // display and sound
        let title_h = ui.line_h(12.5, 600);
        // a desktop has no panel brightness: the tile then drives the external monitors (DDC/CI)
        let ext = st.monitors.as_ref().and_then(|m| m.first()).map(|m| m.level as f32 / 100.0);
        for (id, text_id, title, v) in [(ID_BRIGHT, ID_DISPLAY_TEXT, "Display", st.brightness.or(ext)), (ID_VOL, ID_SOUND_TEXT, "Sound", st.volume),
            (ID_MIC, ID_SOUND_TEXT, "Microphone", st.mic)] {
            if id == ID_MIC && v.is_none() { continue; }
            if id == ID_BRIGHT && v.is_none() && !st.polling[0] && st.monitors.is_some() {
                continue; // nothing adjustable (a monitor without DDC/CI)
            }
            let h = 5.0 + title_h + 5.0 + 26.0 + 5.0;
            tile(ui,0.,y,w,h);
            // One material for the title and slider. Keep their actions separate.
            ui.hit(text_id, 4.0, y, w - 8.0, title_h + 7.0);
            ui.heading(14.,y+5.+title_h/2.,crate::i18n::t(title),14.,None);
            chevron(ui,w-16.,y+5.+title_h/2.);
            let sy = y + 5.0 + title_h + 5.0;
            let ready=v.is_some();
            let v = self.drag.filter(|d| d.0 == id).map(|d| d.1).or(v).unwrap_or(0.0);
            let g = if id == ID_BRIGHT {
                '\u{E706}'
            } else if id == ID_MIC {
                '\u{E720}'
            } else if v <= 0.001 {
                '\u{E74F}'
            } else if v < 0.34 {
                '\u{E993}'
            } else if v < 0.67 {
                '\u{E994}'
            } else {
                '\u{E995}'
            };
            let percent=if ready {format!("{:.0}%",v*100.)} else {"–".to_string()};
            let tw=ui.smooth_label_width(&percent,12.);
            ui.smooth_label_mid(w-31.-tw,y+5.+title_h/2.,&percent,12.,white(188),None);
            slider(ui, id, 10.0, sy, SLIDER_W, v, g, self.elevation(id));
            y += h+8.;
        }


        // Use the same endpoint indices and serialized setter as the Sound page.
        if let Some(outs) = st.outputs.as_ref().filter(|o| !o.is_empty()) {
            let count = outs.len().min(MAX_ROWS);
            let cols = count.min(2);
            let width = (w - 14.) / cols as f32;
            for (i, out) in outs.iter().take(count).enumerate() {
                let x = 7. + (i % cols) as f32 * width;
                let top = y + (i / cols) as f32 * 33.;
                let hot = ui.hit(ID_OUT + i as u32, x, top, width, 32.);
                let bg = if out.default { (36,133,248,198) } else { white(if hot { 46 } else { 22 }) };
                ui.fill(x+3.,top+1.,width-6.,28.,14.,bg);
                ui.glyph(x+19.,top+15.,if out.default {'\u{E73E}'} else {'\u{E767}'},13.,white(235));
                ui.smooth_label_mid(x+31.,top+15.,&out.name,12.,white(245),Some(width-42.));
            }
            y += count.div_ceil(cols) as f32 * 33. + 3.;
        }
        y = draw_batteries(ui, st, y);

        // now playing
        if let Some(m) = &st.media {
            let h = 60.0;
            tile(ui, 0.0, y, w, h);
            let (ax, ay) = (10.0, y + 10.0);
            ui.fill(ax, ay, 40.0, 40.0, 7.0, OFF);
            if let Some(a) = &m.art {
                // square-crop the art into the rounded box
                let side = a.width().min(a.height()) as f32;
                let (sw, sh) = (40.0 * a.width() as f32 / side, 40.0 * a.height() as f32 / side);
                ui.image_rounded(a, ax - (sw - 40.0) / 2.0, ay - (sh - 40.0) / 2.0, sw, sh, (ax, ay, 40.0, 40.0), 7.0);
            } else {
                ui.fill(ax,ay,40.,40.,8.,(54,115,229,215));
                ui.glyph(ax+20.,ay+20.,'\u{E8D6}',20.,white(245));
            }
            let ctrl_w = 3.0 * 28.0;
            let tx = ax + 40.0 + 10.0;
            let tw = w - tx - ctrl_w - 10.0 - 6.0;
            ui.heading(tx,y+21.,&m.title,13.5,Some(tw));
            ui.smooth_label_mid(tx,y+40.,&m.artist,12.,white(194),Some(tw));
            let mut bx = w - 10.0 - ctrl_w;
            for (index,id) in [ID_PREV,ID_PLAY,ID_NEXT].into_iter().enumerate() {
                if !m.can(index as u8) { bx+=28.;continue; }
                let by = y + (h - 28.0) / 2.0;
                ui.hit(id,bx,by,28.,28.);
                let (x,y)=(bx+14.,by+14.);
                if id==ID_PLAY && m.playing {
                    for dx in [-6.,1.5] {ui.fill(x+dx,y-7.,4.5,14.,1.3,white(255));}
                }else{
                    let dir=if id==ID_PREV {-1.}else{1.};
                    let size=if id==ID_PLAY {7.5}else{5.4};
                    let mut p=tiny_skia::PathBuilder::new();
                    p.move_to(x-dir*size*0.72,y-size);
                    p.line_to(x+dir*size*0.93,y);
                    p.line_to(x-dir*size*0.72,y+size);
                    p.close();
                    ui.mark(p,white(249),0.);
                    if id!=ID_PLAY {ui.line(x+dir*5.6,y-4.8,x+dir*5.6,y+4.8,2.,white(246));}
                }
                bx += 28.0;
            }
            y += h + 8.0;
        }
        y+=1.;
        let actions=[
            (ID_OVERVIEW,'\u{E7C4}',if zh {"窗口概览"} else {"Overview"}),
            (ID_STAGE,'\u{E8A9}',if zh {"台前调度"} else {"Stage"}),
            (ID_NOTIFICATIONS,'\u{EA8F}',if zh {"通知设置"} else {"Notifications"}),
            (ID_MIXER,'\u{E9E9}',if zh {"混音器"} else {"Mixer"}),
            (ID_SAVER_DOT,'\u{EC0A}',if zh {"节能模式"} else {"Saver"}),
        ];
        let count=if st.saver_tile.is_some(){5}else{4};
        let step=w/count as f32;
        for (i,&(id,g,label)) in actions[..count].iter().enumerate() {
            let x=(i as f32+0.5)*step;
            let cy=y+27.;
            let hot=ui.hit(id,x-step/2.,y,step,70.);
            let on=id==ID_SAVER_DOT && st.saver_tile==Some(true);
            if id==ID_STAGE && crate::stage::enabled() {ui.circle(x,cy,22.,(41,134,252,255));}
            else if on {ui.circle(x,cy,22.,(50,191,107,255));}
            else {ui.inset(x-22.,cy-22.,44.,44.,false,hot);}
            symbol(ui,id,x,cy,g);
            let tw=ui.smooth_label_width(label,11.5).min(step-2.);
            ui.smooth_label_mid(x-tw/2.,cy+36.,label,11.5,white(226),Some(step-2.));
        }
        y+=73.;
        if self.offer {
            for (id,x,label) in [(8101,0.,if zh{"去点 Star"}else{"Star on GitHub"}),(8102,w/2.,if zh{"不再提醒"}else{"Don’t ask again"})]{
                let hot=ui.hit(id,x,y,w/2.,32.);
                ui.text_mid(x+10.,y+16.,label,12.,500,white(if hot{255}else{190}),w/2.-12.);
            }
            y+=32.;
        }
        y
    }

    fn draw_power(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Power Mode"));
        if st.pc.is_some()||!st.devices.is_empty(){
            y=section(ui,y,crate::i18n::t("Batteries"));
            if let Some(pc)=&st.pc{ui.heading(12.,y+14.,pc,14.,Some(w-24.));y+=30.;}
            for d in &st.devices{
                let level=if d.known{format!("{}%",d.level)}else{"–".into()};
                ui.smooth_label_mid(12.,y+14.,&d.name,13.,white(226),Some(w-84.));
                ui.smooth_label_mid(w-58.,y+14.,&level,13.,white(245),Some(52.));y+=29.;
            }
            y+=8.;
        }
        for (i, (name, _)) in sysctl::POWER_MODES.iter().enumerate() {
            let g = ['\u{EC0A}', '\u{E83F}', '\u{E945}'][i];
            y += choice_row(ui, ID_PM + i as u32, y, w, g, crate::i18n::t(name), None, self.power == i);
        }
        if st.saver.unwrap_or(self.saver) {
            y += 6.0;
            y += ui.text_wrap(10.0, y, crate::i18n::t("Energy Saver is on, so Windows runs at Efficiency until it turns off."), 11.5, 400, white(0x99), w - 20.0);
        }
        footer(ui, y, w, crate::i18n::t("Power Settings…"))
    }

    fn draw_sound(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Sound"));
        let v = self.drag.filter(|d| d.0 == ID_VOL).map(|d| d.1).or(st.volume).unwrap_or(0.0);
        slider(ui, ID_VOL, 10.0, y, SLIDER_W, v, vol_glyph(v), self.elevation(ID_VOL));
        y += 26.0 + 12.0;
        if let Some(v)=st.mic{
            y=section(ui,y,crate::i18n::t("Microphone"));
            slider(ui,ID_MIC,10.,y,SLIDER_W,v,'\u{E720}',self.elevation(ID_MIC));
            y+=38.;
        }
        y = section(ui, y, crate::i18n::t("Output"));
        match &st.outputs {
            None => y += note(ui, y, w, crate::i18n::t("Loading…")),
            Some(o) if o.is_empty() => y += note(ui, y, w, crate::i18n::t("No output devices")),
            Some(outs) => {
                for (i, o) in outs.iter().take(MAX_ROWS).enumerate() {
                    let n = o.name.to_lowercase();
                    let g = if ["headphone", "headset", "earbud", "buds", "airpods"].iter().any(|k| n.contains(k)) { '\u{E7F6}' } else { '\u{E767}' };
                    y += choice_row(ui, ID_OUT + i as u32, y, w, g, &o.name, None, o.default);
                }
            }
        }
        footer(ui, y, w, crate::i18n::t("Sound Settings…"))
    }

    fn draw_display(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Display"));
        let lh = ui.line_h(11.5, 600);
        let mut any = false;
        if let Some(b) = st.brightness {
            any = true;
            ui.text(10.0, y, crate::i18n::t("Built-in Display"), 11.5, 600, white(0x99), w - 20.0);
            y += lh + 4.0;
            let v = self.drag.filter(|d| d.0 == ID_BRIGHT).map(|d| d.1).unwrap_or(b);
            slider(ui, ID_BRIGHT, 10.0, y, SLIDER_W, v, '\u{E706}', self.elevation(ID_BRIGHT));
            y += 26.0 + 10.0;
        }
        for (i, m) in st.monitors.iter().flatten().take(MAX_ROWS).enumerate() {
            any = true;
            let id = ID_MON + i as u32;
            ui.text(10.0, y, &m.name, 11.5, 600, white(0x99), w - 20.0);
            y += lh + 4.0;
            let v = self.drag.filter(|d| d.0 == id).map(|d| d.1).unwrap_or(m.level as f32 / 100.0);
            slider(ui, id, 10.0, y, SLIDER_W, v, '\u{E706}', self.elevation(id));
            y += 26.0 + 10.0;
        }
        if !any {
            let msg = if st.monitors.is_none() { "Looking for displays…" } else { "This display's brightness can't be changed from Windows (DDC/CI is off or unsupported)." };
            y += note(ui, y, w, crate::i18n::t(msg));
        }
        // dark mode lives here too, as a switch row
        y += 2.0;
        let rh = 32.0;
        ui.row(ID_DARK, 0.0, y, w, rh);
        ui.glyph(22.0, y + rh / 2.0, '\u{E708}', 13.0, white(0xF2));
        ui.text_mid(42.0, y + rh / 2.0, crate::i18n::t("Dark Mode"), 12.5, 500, white(0xF2), w - 42.0 - 52.0);
        ui.switch(ID_DARK, w - 10.0 - 36.0, y + (rh - 20.0) / 2.0, self.dark);
        y += rh;
        footer(ui, y, w, crate::i18n::t("Display Settings…"))
    }

    fn draw_bluetooth(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Bluetooth"));
        if let Some(on) = st.bt {
            ui.switch(ID_BT_DOT, w - 10.0 - 36.0, 4.0, on);
        }
        match st.bt {
            None if st.bt_looked => y += note(ui, y, w, crate::i18n::t("No Bluetooth adapter found.")),
            None => y += note(ui, y, w, crate::i18n::t("Loading…")),
            Some(false) => y += note(ui, y, w, crate::i18n::t("Bluetooth is off.")),
            Some(true) => {
                y = section(ui, y, crate::i18n::t("My Devices"));
                let batt=&st.devices;
                match &st.bt_devs {
                    None => y += note(ui, y, w, crate::i18n::t("Looking for devices…")),
                    Some(d) if d.is_empty() => y += note(ui, y, w, crate::i18n::t("No paired devices")),
                    Some(devs) => {
                        for (i, d) in devs.iter().take(MAX_ROWS).enumerate() {
                            let mut sub = crate::i18n::t(if d.connected { "Connected" } else { "Not Connected" }).to_string();
                            let n = d.name.to_lowercase();
                            if let Some(b) = batt.iter().find(|b| b.known && { let bn = b.name.to_lowercase(); bn.contains(&n) || n.contains(&bn) }) {
                                sub = format!("{sub} · {}%", b.level);
                            }
                            let g = if ["headphone", "headset", "earbud", "buds", "airpods"].iter().any(|k| n.contains(k)) {
                                '\u{E7F6}'
                            } else if n.contains("mouse") || n.contains("mx ") {
                                '\u{E962}'
                            } else if n.contains("keyboard") || n.contains("keys") {
                                '\u{E765}'
                            } else if n.contains("controller") || n.contains("gamepad") {
                                '\u{E7FC}'
                            } else {
                                '\u{E702}'
                            };
                            y += choice_row(ui, ID_BT_DEV + i as u32, y, w, g, &d.name, Some(&sub), d.connected);
                        }
                    }
                }
            }
        }
        footer(ui, y, w, crate::i18n::t("Bluetooth Settings…"))
    }
}

fn vol_glyph(v: f32) -> char {
    if v <= 0.001 {
        '\u{E74F}'
    } else if v < 0.34 {
        '\u{E993}'
    } else if v < 0.67 {
        '\u{E994}'
    } else {
        '\u{E995}'
    }
}

/// Back chevron and the page title; returns where the page's content starts.
fn header(ui: &mut Ui, title: &str) -> f32 {
    if ui.hit(ID_BACK, 0.0, 0.0, 28.0, 28.0) {
        ui.circle(14.0, 14.0, 14.0, white(0x1C));
    }
    ui.glyph(14.0, 14.0, '\u{E76B}', 11.0, white(0xF2));
    ui.text_mid(32.0, 14.0, title, 13.5, 600, white(0xF2), 0.0);
    36.0
}

fn section(ui: &mut Ui, y: f32, label: &str) -> f32 {
    ui.text(10.0, y, label, 11.5, 600, white(0x80), 0.0);
    y + ui.line_h(11.5, 600) + 4.0
}

fn note(ui: &mut Ui, y: f32, w: f32, msg: &str) -> f32 {
    ui.text_wrap(10.0, y, msg, 11.5, 400, white(0x99), w - 20.0) + 6.0
}

/// A row with a round icon (blue when chosen or connected), a name, an optional status line and a check.
#[allow(clippy::too_many_arguments)]
fn choice_row(ui: &mut Ui, id: u32, y: f32, w: f32, g: char, title: &str, sub: Option<&str>, on: bool) -> f32 {
    let h = if sub.is_some() { 42.0 } else { 36.0 };
    ui.row(id, 0.0, y, w, h);
    let cy = y + h / 2.0;
    ui.circle(24.0, cy, 13.0, if on { ACCENT4 } else { OFF });
    ui.glyph(24.0, cy, g, 12.0, white(0xFF));
    let tx = 46.0;
    let tw = w - tx - 30.0;
    match sub {
        Some(s) => {
            let (h1, h2) = (ui.line_h(13.0, 500), ui.line_h(11.5, 400));
            let ty = cy - (h1 + h2) / 2.0;
            ui.text(tx, ty, title, 13.0, 500, white(0xF2), tw);
            ui.text(tx, ty + h1, s, 11.5, 400, white(0xBB), tw);
        }
        None => {
            ui.text_mid(tx, cy, title, 12.5, 500, white(0xF2), tw);
        }
    }
    if on && sub.is_none() {
        ui.glyph(w - 16.0, cy, '\u{E73E}', 11.0, white(0xF2));
    }
    h
}

/// Divider and the "X Settings…" link at the bottom of a page; returns the content height.
fn footer(ui: &mut Ui, y: f32, w: f32, label: &str) -> f32 {
    ui.fill(6.0, y + 5.0, w - 12.0, 1.0, 0.0, white(0x1A));
    let ry = y + 10.0;
    ui.row(ID_FOOTER, 0.0, ry, w, 28.0);
    ui.text_mid(10.0, ry + 14.0, label, 12.5, 400, white(0xE6), w - 20.0);
    ry + 28.0
}

// Keep percentages separate from device names so a long name never hides the level.
fn draw_batteries(ui: &mut Ui, st: &State, y: f32) -> f32 {
    let unknown = st.bt_devs.iter().flatten().filter(|d| {
        st.bt == Some(true) && d.connected &&
            !st.devices.iter().any(|b| b.name.eq_ignore_ascii_case(&d.name))
    });
    let count = usize::from(st.pc.is_some()) + st.devices.len() + unknown.clone().count();
    if count == 0 { return y; }
    let cols = count.min(2);
    let width = (ui.w-12.) / cols as f32;
    let h = count.div_ceil(cols) as f32 * 30.;
    ui.hit(ID_ENERGY, 0., y, ui.w, h);
    let mut i = 0;
    let mut cell = |name: &str, value: &str, tint| {
        let x = 6. + (i % cols) as f32 * width;
        let cy = y + (i / cols) as f32 * 30. + 15.;
        ui.glyph(x+12.,cy,'\u{E83F}',14.,tint);
        let tw = ui.smooth_label_width(value,12.);
        ui.smooth_label_mid(x+25.,cy,name,12.,white(224),Some(width-tw-40.));
        ui.smooth_label_mid(x+width-tw-7.,cy,value,12.,white(248),Some(tw+2.));
        i += 1;
    };
    if let Some(pc) = &st.pc {
        let pct = pc.split_whitespace().nth(1).unwrap_or("–");
        cell("PC",pct,if pc.contains('+') {(132,232,166,255)} else {white(210)});
    }
    for d in &st.devices {
        let text = if d.known {format!("{}%",d.level)} else {"–".to_owned()};
        let tint = if !d.known {white(145)} else if d.level <= 20 {(255,142,117,255)} else {(132,232,166,255)};
        cell(&d.name,&text,tint);
    }
    for d in unknown { cell(&d.name,"–",white(145)); }
    y + h + 8.
}

fn tile(ui: &mut Ui, x: f32, y: f32, w: f32, _h: f32) {
    ui.fill(x+12.,y-3.,w-24.,0.8,0.4,white(38));
}

fn chevron(ui:&mut Ui,x:f32,y:f32) {
    let mut p=tiny_skia::PathBuilder::new();
    p.move_to(x-1.6,y-3.5);p.line_to(x+1.6,y);p.line_to(x-1.6,y+3.5);
    ui.mark(p,white(169),1.45);
}

fn symbol(ui:&mut Ui,id:u32,x:f32,y:f32,fallback:char){
    let ink=white(252);
    let mut p=tiny_skia::PathBuilder::new();
    match id {
        ID_WIFI_DOT=>ui.wifi(x-10.,y-7.,20.,15.,3,false),
        ID_BT_DOT=>{
            p.move_to(x-5.,y-5.);p.line_to(x+5.,y+4.);p.line_to(x,y+9.);
            p.line_to(x,y-9.);p.line_to(x+5.,y-4.);p.line_to(x-5.,y+5.);
            ui.mark(p,ink,1.85);
        }
        ID_DARK=>{
            p.move_to(x+8.,y+2.);
            p.cubic_to(x+5.,y+12.,x-9.,y+9.,x-8.,y-1.);
            p.quad_to(x-7.,y-8.,x-1.,y-8.);
            p.cubic_to(x-4.,y-1.,x+2.,y+4.,x+8.,y+2.);
            p.close();ui.mark(p,ink,0.);
        }
        ID_POWER_DOT=>{
            p.move_to(x+3.,y-10.);p.line_to(x-7.,y+1.);p.line_to(x-1.,y+1.);
            p.line_to(x-3.,y+10.);p.line_to(x+7.,y-2.);p.line_to(x+1.,y-2.);
            p.close();ui.mark(p,ink,0.);
        }
        ID_STAGE=>{
            for dy in [-8.,-2.,4.] {ui.fill(x-10.,y+dy,4.,4.,1.,ink);}
            ui.fill(x-4.,y-8.,14.,16.,2.5,ink);
        }
        ID_OVERVIEW=>{
            for (a,b,w,h) in [(-10.,-8.,11.,9.),(3.,-8.,7.,9.),(-10.,3.,7.,5.),(-1.,3.,11.,5.)] {
                ui.fill(x+a,y+b,w,h,1.6,ink);
            }
        }
        ID_NOTIFICATIONS=>{
            p.move_to(x-8.,y+5.);p.cubic_to(x-4.,y+1.,x-8.,y-8.,x,y-8.);
            p.cubic_to(x+8.,y-8.,x+4.,y+1.,x+8.,y+5.);p.close();
            ui.mark(p,ink,0.);ui.line(x-1.,y+7.5,x+1.,y+7.5,2.4,ink);
        }
        ID_MIXER=>for (a,b) in [(-7.,2.),(0.,-4.),(7.,3.)] {
            ui.line(x+a,y-8.,x+a,y+8.,1.6,ink);ui.circle(x+a,y+b,2.7,ink);
        },
        ID_SAVER_DOT=>{
            p.move_to(x-6.,y+5.);p.quad_to(x-9.,y-5.,x+9.,y-9.);
            p.quad_to(x+9.,y+10.,x-4.,y+6.);p.line_to(x+4.,y-4.);
            p.close();ui.mark(p,ink,0.);ui.line(x-9.,y+9.,x-4.,y+3.,1.8,ink);
        }
        _=>ui.glyph(x,y,fallback,18.,ink),
    }
}

/// Round icon button (toggles) and title/subtitle beside it (opens more).
#[allow(clippy::too_many_arguments)]
fn toggle(ui: &mut Ui, x: f32, y: f32, w: f32, g: char, title: &str, sub: &str, on: bool, dot_id: u32, text_id: u32) {
    let cy=y+28.5;
    ui.hit(text_id,x,y,w,57.);
    ui.hit(dot_id,x+4.,y+6.,44.,45.);
    if y==0. {ui.fill(x+11.,y+60.,w-22.,0.7,0.35,white(32));}
    let cx=x+26.;
    let active=match dot_id {ID_DARK=>(125,91,235,255),ID_POWER_DOT=>(48,177,105,255),_=>ACCENT4};
    ui.circle(cx,cy,18.,if on {active}else{(14,26,47,90)});
    // The icon is part of the card. Only the outer glass carries a rim.
    symbol(ui,dot_id,cx,cy,g);
    if text_id!=dot_id {chevron(ui,x+w-12.,cy);}
    ui.heading(x+51.,cy-9.,title,13.5,Some(w-70.));
    ui.smooth_label_mid(x+51.,cy+10.,sub,12.,white(204),Some(w-70.));
}

/// Keep the whole 26 DIP row interactive, including the glyph and the track ends.
fn slider(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, v: f32, g: char, lift:f32) {
    ui.hit(id,x,y-3.,w,32.);
    let v=v.clamp(0.,1.);
    let sun=g=='\u{E706}';
    let cy=y+13.;
    let left=x+TRACK_INSET;
    let span=w-TRACK_INSET;
    let cx=left+THUMB+(span-2.*THUMB)*v;
    let r=THUMB+2.8*lift;
    let track=(left+THUMB-r,cy-r,span+2.*(r-THUMB),2.*r);
    let (tx,ty,tw,th)=track;
    let width=cx+r-tx;
    let (a,b,c)=if sun {(255,193,69)} else {(90,186,255)};
    let energy=lift.max(0.);
    ui.fill(tx,ty,tw,th,r,(3,8,20,119));
    ui.outline(tx,ty,tw,th,r,0.9,white(52));
    ui.fill(tx,ty,width,th,r,(247,249,255,243));
    ui.light((tx,ty,width,th),r,(cx,cy),94.,(a,b,c,(19.+energy*100.) as u8),0);
    if energy>0. {
        ui.light(track,r,(cx,cy),58.,(a,b,c,(energy*76.) as u8),205);
        // A convex highlight stays centred at the actual input point even at 0 and 100%.
        let lens=r-1.6;
        ui.circle(cx,cy,lens,white((90.*energy) as u8));
        ui.outline(cx-lens,cy-lens,2.*lens,2.*lens,lens,1.2,white((235.*energy) as u8));
        ui.light((cx-lens,cy-lens,2.*lens,2.*lens),lens,(cx-3.,cy-lens),lens*1.5,
            white((187.*energy) as u8),0);
    }
    let x=left+THUMB;
    let ink=(38,49,67,255);
    if id==ID_MIC {
        ui.fill(x-2.5,cy-7.,5.,9.,2.5,ink);
        ui.line(x,cy+3.,x,cy+7.,1.4,ink);
        ui.line(x-3.,cy+7.,x+3.,cy+7.,1.4,ink);
        let mut p=tiny_skia::PathBuilder::new();
        p.move_to(x-5.,cy-1.);p.cubic_to(x-5.,cy+6.,x+5.,cy+6.,x+5.,cy-1.);
        ui.mark(p,ink,1.3);
    }else if sun {
        let core=2.45+1.5*v+0.45*lift;
        ui.circle(x,cy,core,ink);
        for i in 0..8 {
            let (dy,dx)=(i as f32*std::f32::consts::FRAC_PI_4+v*0.68).sin_cos();
            let start=core+1.7;
            let end=start+1.05+1.65*v+lift;
            ui.line(x+start*dx,cy+start*dy,x+end*dx,cy+end*dy,1.35,ink);
        }
    } else {
        let k=1.+0.12*lift;
        let mut p=tiny_skia::PathBuilder::new();
        p.move_to(x-7.*k,cy-2.5*k);p.line_to(x-4.*k,cy-2.5*k);p.line_to(x,cy-6.*k);
        p.line_to(x,cy+6.*k);p.line_to(x-4.*k,cy+2.5*k);p.line_to(x-7.*k,cy+2.5*k);p.close();
        ui.mark(p,ink,0.);
        if v<=0.001 {
            ui.line(x+3.,cy-2.,x+7.,cy+2.,1.4,ink);ui.line(x+3.,cy+2.,x+7.,cy-2.,1.4,ink);
        }else{
            for i in 0..3 {
                let strength=(3.*v-i as f32).clamp(0.,1.);
                if i>0 && strength==0. {break}
                let r=(1.7+i as f32*2.1+0.65*strength)*k;
                let mut p=tiny_skia::PathBuilder::new();
                p.move_to(x+1.+r*0.79,cy-r);
                p.quad_to(x+1.+r*1.48,cy,x+1.+r*0.79,cy+r);
                ui.mark(p,(38,49,67,if i==0 {255}else{(strength*255.) as u8}),1.36);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_switch_coalesces_requests_and_rejects_late_samples() {
        let mut change = OutputChange::default();
        let before = change.snapshot();
        assert!(change.enqueue("speaker".into()));
        let during = change.snapshot();
        assert!(!change.enqueue("monitor".into()));
        assert!(!change.enqueue("headphones".into()));
        assert_eq!(change.pending.take().as_deref(), Some("headphones"));
        change.running = false;
        assert!(!change.accepts(before));
        assert!(!change.accepts(during));
        assert!(change.accepts(change.snapshot()));
    }

    #[test]
    fn wheel_and_escape_do_not_leak_between_controls() {
        let mut cc=ControlCenter::new();
        cc.page=Page::Display;
        cc.st.lock().unwrap().volume=Some(0.5);
        cc.hover(Some(ID_VOL));
        cc.wheel(60);
        assert_eq!(cc.wheel_delta,60);
        cc.hover(Some(ID_BRIGHT));
        assert_eq!(cc.wheel_delta,0);
        cc.set_slider(ID_BRIGHT,0.2);
        assert!(cc.drag.is_none());
        assert!(matches!(cc.escape(),Cmd::None));
        assert!(cc.hovered.is_none());
        assert!(matches!(cc.escape(),Cmd::Close));
    }

    #[test]
    #[ignore = "render control center to local preview"]
    fn tahoe_controls_live() {
        crate::i18n::set("zh-CN");
        let mut cc=ControlCenter::new();
        {
            let mut st=cc.st.lock().unwrap();
            st.wifi_on=Some(true);
            st.wifi_sub="Tahoe_5G".into();
            st.bt=Some(true);
            st.saver_tile=Some(false);
            st.brightness=Some(0.7);
            st.volume=Some(0.42);
            st.mic=Some(0.63);
            st.pc=Some("PC  86%".to_string());
            st.devices.push(crate::wireless::Device{id:"bt:1".into(),name:"Buds".into(),kind:crate::wireless::Kind::Headset,level:72,known:true,charging:false,asleep:false});
            st.outputs=Some(vec![sysctl::AudioOut{id:"preview".into(),name:"Buds".into(),default:true},sysctl::AudioOut{id:"speaker".into(),name:"扬声器 (Realtek Audio)".into(),default:false}]);
            st.media=Some(Media{source:String::new(),buttons:7,liked:None,title:"夜曲".into(),artist:"周杰伦".into(),playing:false,art:None});
        }
        for scale in [1.,1.25,1.5,2.] {
            let (pm,spots)=crate::flyout::control_preview(&mut cc,scale);
            for id in [ID_MIC,ID_OUT,ID_OUT+1,ID_ENERGY,ID_BRIGHT,ID_VOL,ID_MIXER,ID_OVERVIEW,ID_STAGE,ID_NOTIFICATIONS,ID_PLAY,ID_POWER_DOT,ID_WIFI_DOT,ID_BT_DOT,ID_SAVER_DOT] {
                let hit=spots.iter().find(|s|s.id==id).unwrap();
                assert!(hit.x>=0. && hit.x+hit.w<=PANEL_W-2.*(PAD+crate::flyout::MARGIN)+0.1);
                assert_eq!(spots.iter().rev().find(|s| (hit.x+hit.w/2.-s.x).abs()<=s.w && hit.x+hit.w/2.>=s.x &&
                    hit.y+hit.h/2.>=s.y && hit.y+hit.h/2.<s.y+s.h).unwrap().id,id);
            }
            if scale==1.5 {
                assert!(crate::gfx::save_png("target/cc-tahoe.png",pm.width(),pm.height(),pm.data()));
                for (id,file) in [(ID_MIC,"mic"),(ID_BT_DOT,"hover"),(ID_DARK,"moon"),(ID_DISPLAY_TEXT,"display"),(ID_BRIGHT,"sun"),(ID_VOL,"volume")] {
                    let s=spots.iter().find(|s|s.id==id).unwrap();
                    let down=ControlCenter::is_slider(id).then_some(id);
                    let x=if id==ID_DARK {s.x+26.}else if down.is_none(){s.x+s.w/2.}else{s.x+THUMB+(s.w-2.*THUMB)*if id==ID_VOL{0.42}else{0.7}};
                    cc.lift=down.map(|key|(key,std::time::Instant::now(),1.,true));
                    let (lit,hits)=crate::flyout::pointer_preview(&mut cc,scale,Some((x,s.y+s.h/2.)),down);
                    assert_eq!(hits.len(),spots.len());
                    assert_ne!(pm.data(),lit.data());
                    assert!(crate::gfx::save_png(&format!("target/cc-{file}.png"),lit.width(),lit.height(),lit.data()));
                }
                cc.lift=None;
            }
        }
    }

    #[test]
    fn slider_thumb_and_pointer_agree() {
        let cc = ControlCenter::new();
        for v in [0.,0.02,0.25,0.5,0.9,1.] {
            let fx=(TRACK_INSET+THUMB+(SLIDER_W-TRACK_INSET-2.*THUMB)*v)/SLIDER_W;
            assert!((cc.slider_value(ID_VOL,fx,SLIDER_W)-v).abs()<0.0001);
        }
    }

    /// Render every page with this machine's real devices to target/cc_<page>.png
    /// (cargo test --release cc_snapshot -- --ignored --nocapture).
    #[test]
    #[ignore]
    fn home_devices_read_only() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let mut cc = ControlCenter::new();
        let mut st = cc.st.lock().unwrap();
        st.mic = sysctl::microphone();
        st.outputs = Some(sysctl::audio_outputs());
        st.bt_devs = Some(sysctl::bt_paired());
        st.devices = crate::wireless::bluetooth();
        st.bt = Some(true);
        let outputs = st.outputs.as_ref().unwrap().len();
        let mic = st.mic.is_some();
        let connected = st.bt_devs.iter().flatten().filter(|d| d.connected).count();
        let batteries = st.devices.len();
        println!("outputs={outputs}, mic={mic}, connected={connected}, bluetooth_levels={batteries}");
        drop(st);
        let (_, hits) = crate::flyout::control_preview(&mut cc, 1.25);
        assert_eq!(hits.iter().any(|h| h.id == ID_MIC), mic);
        assert_eq!(hits.iter().filter(|h| (ID_OUT..ID_OUT + MAX_ROWS as u32).contains(&h.id)).count(), outputs.min(MAX_ROWS));
        assert_eq!(hits.iter().any(|h| h.id == ID_ENERGY), connected + batteries > 0);
    }

    #[test]
    #[ignore]
    fn cc_snapshot() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let outs = sysctl::audio_outputs();
        let mons = sysctl::monitors();
        let devs = sysctl::bt_paired();
        println!("outputs: {:?}", outs.iter().map(|o| (&o.name, o.default)).collect::<Vec<_>>());
        println!("monitors: {:?}", mons.iter().map(|m| (&m.name, m.level)).collect::<Vec<_>>());
        println!("energy saver: {:?}", sysctl::energy_saver_on());
        println!("bt: {:?}", devs.iter().map(|d| (&d.name, d.connected)).collect::<Vec<_>>());
        for (lang, sfx) in [("en", ""), ("id", "_id")] {
            crate::i18n::set(lang);
            let mut cc = ControlCenter::new();
            {
                let mut s = cc.st.lock().unwrap();
                s.wifi_on = Some(true);
                s.wifi_sub = "Home".into();
                s.bt = Some(true);
                s.bt_looked = true;
                s.volume = sysctl::volume();
                s.brightness = sysctl::brightness().map(|b| b as f32 / 100.0);
                s.saver = Some(false);
                // this machine's Energy Saver, or an off tile where it has none, so the row is always in the picture
                s.saver_tile = sysctl::energy_saver_on().or(Some(false));
                s.monitors = Some(sysctl::monitors());
                s.outputs = Some(sysctl::audio_outputs());
                s.bt_devs = Some(sysctl::bt_paired());
            }
            for (page, name) in [(Page::Main, "main"), (Page::Power, "power"), (Page::Sound, "sound"), (Page::Display, "display"), (Page::Bluetooth, "bluetooth")] {
                cc.page = page;
                let (w, h, px) = crate::flyout::snapshot(&mut cc, 1.25);
                let path = format!(r"{}\target\cc_{name}{sfx}.png", env!("CARGO_MANIFEST_DIR"));
                assert!(crate::gfx::save_png(&path, w, h, &px));
            }
        }
        crate::i18n::set("en");
    }
}
