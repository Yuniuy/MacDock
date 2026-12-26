//! Event-driven Stage Manager. The collapsed edge has no timer, thumbnail or retained bitmap.
//! Only ordinary, user-restorable top-level windows are ever minimized.
use crate::{display, gfx, shell};
#[cfg(test)]
#[path = "stage_desktop.rs"]
mod test_desktop;
#[path = "stage_guard.rs"]
mod guard;
pub(crate) use guard::recover_interrupted;
use windows::core::w;
use windows::Win32::Foundation::{BOOL, COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use std::{cell::RefCell,time::Instant};

use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering};
pub static TRACK_TAP:AtomicBool=AtomicBool::new(false);
static SERIAL:AtomicUsize=AtomicUsize::new(0);
static CHECKING:AtomicBool=AtomicBool::new(false);
const WALLPAPER:u32=WM_APP+75;
thread_local! {static DOWN:std::cell::Cell<Option<(POINT,Instant)>>=const{std::cell::Cell::new(None)};}

fn desktop_surface(p:POINT)->bool{
    unsafe{
        let h=WindowFromPoint(p);
        crate::is_desktop(GetAncestor(h,GA_ROOT)) &&
            matches!(crate::class_of(h).as_str(),"SysListView32"|"SHELLDLL_DefView"|"WorkerW"|"Progman")
    }
}
unsafe fn blank(p:POINT)->bool{
    use windows::Win32::UI::Accessibility::AccessibleObjectFromPoint;
    if !desktop_surface(p){return false;}
    let h=WindowFromPoint(p);
    if crate::class_of(h)!="SysListView32"{return true;}
    let mut obj=None;
    let mut child=windows::core::VARIANT::default();
    if AccessibleObjectFromPoint(p,&mut obj,&mut child).is_err(){return false;}
    // CHILDID_SELF and ROLE_SYSTEM_LIST. Never interpret a failed hit test as wallpaper.
    i32::try_from(&child)==Ok(0) && obj.and_then(|o|o.get_accRole(&child).ok())
        .and_then(|v|i32::try_from(&v).ok())==Some(33)
}
fn click(a:POINT,b:POINT,ms:u128)->bool{ms<500 && a.x.abs_diff(b.x)<4 && a.y.abs_diff(b.y)<4}
pub fn tap(p:POINT,down:bool){
    if !enabled(){return;}
    let seq=SERIAL.fetch_add(1,Ordering::Relaxed)+1;
    if down{
        DOWN.set(desktop_surface(p).then(||(p,Instant::now())));
        return;
    }
    let Some((a,t))=DOWN.take() else{return;};
    if !click(a,p,t.elapsed().as_millis()) || !desktop_surface(p) ||
        [VK_SHIFT,VK_CONTROL,VK_MENU].iter().any(|k|unsafe{GetAsyncKeyState(k.0 as i32)}<0){return;}
    let Some(host)=RAILS.with(|v|v.borrow().iter().find(|r|!r.blocked && r.engaged && contains(r.screen,p)).map(|r|r.host.0 as usize)) else{return;};
    if CHECKING.swap(true,Ordering::Acquire){return;}
    // Explorer accessibility providers can stall. Keep both UI and input threads free.
    if std::thread::Builder::new().spawn(move||unsafe{
        use windows::Win32::System::Com::*;
        if CoInitializeEx(None,COINIT_APARTMENTTHREADED).is_ok(){
            let ok=blank(p) && (a==p || blank(a));
            CoUninitialize();
            if ok && t.elapsed().as_millis()<650 && SERIAL.load(Ordering::Relaxed)==seq {
                let _=PostMessageW(HWND(host as *mut _),WALLPAPER,WPARAM(seq),LPARAM(0));
            }
        }
        CHECKING.store(false,Ordering::Release);
    }).is_err(){CHECKING.store(false,Ordering::Release);}
}

const LIMIT:usize=5;
const CLOSE:usize=1;
const MOTION:usize=2;
const FOLLOW:usize=3;
const EDGE:usize=4;
const REVEAL:usize=5;
const START:usize=6;
const RETURN:usize=7;
const SETTLE:usize=8;
const GEOMETRY:usize=9;
use windows::Win32::UI::Accessibility::{SetWinEventHook,UnhookWinEvent,HWINEVENTHOOK};
thread_local!{
    static LOCATION:std::cell::Cell<Option<HWINEVENTHOOK>>=const{std::cell::Cell::new(None)};
    static PENDING:std::cell::Cell<Option<HWND>>=const{std::cell::Cell::new(None)};
}
// Out-of-context callbacks run on the UI thread. Coalesce drag bursts into
// one outstanding update and ignore accessibility events for child objects.
unsafe extern "system" fn location(_:HWINEVENTHOOK,_:u32,h:HWND,obj:i32,child:i32,_:u32,_:u32){
    if obj!=0 || child!=0 || h.is_invalid() || PENDING.get().is_some() || h!=GetForegroundWindow(){return;}
    RAILS.with(|v|{
        let Ok(rails)=v.try_borrow() else{return;};
        if let Some(r)=rails.first(){
            PENDING.set(Some(r.host));
            if SetTimer(r.host,GEOMETRY,45,None)==0{PENDING.set(None);}
        }
    });
}
fn track_geometry(on:bool){
    if !on{
        if let Some(host)=PENDING.take(){cancel(host,GEOMETRY);}
        if let Some(hook)=LOCATION.take(){unsafe{let _=UnhookWinEvent(hook);}}
    }else if LOCATION.get().is_none(){
        let hook=unsafe{SetWinEventHook(0x800B,0x800B,None,Some(location),0,0,2)};
        if !hook.is_invalid(){LOCATION.set(Some(hook));}
    }
}
pub fn geometry(h:HWND,msg:u32,wp:usize)->bool{
    if msg!=WM_TIMER || wp!=GEOMETRY || PENDING.get()!=Some(h){return false;}
    PENDING.set(None);
    cancel(h,GEOMETRY);
    true
}
thread_local! {static LEFT_DOCK:std::cell::Cell<Option<(RECT,i32)>>=const{std::cell::Cell::new(None)};}
fn inset(screen:RECT)->i32{
    LEFT_DOCK.get().filter(|(s,_)|*s==screen).map_or(0,|(_,px)|px)
}
pub fn set_dock_inset(next:Option<(RECT,i32)>){
    let old=LEFT_DOCK.replace(next);
    if old==next{return;}
    RAILS.with(|rails|for r in rails.borrow_mut().iter_mut(){
        if [old,next].iter().flatten().any(|(s,_)|*s==r.screen){
            if r.open {r.paint();}else{r.collapse();}
        }
    });
}
thread_local! {
    static SIDEBAR:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    static ICONS_ONLY:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
pub fn set_icons_only(on:bool){
    if ICONS_ONLY.replace(on)==on{return;}
    RAILS.with(|v|{
        let Ok(mut rails)=v.try_borrow_mut() else{return};
        for rail in rails.iter_mut(){
            rail.thumbs.clear();
            if !on {rail.probe=guard::Probe::default();}
            if rail.open {rail.paint();}
        }
    });
    if enabled(){stage_diagnostics();}
}
pub fn set_sidebar(on:bool){
    SIDEBAR.set(on);
    track_geometry(on && enabled());
    RAILS.with(|v|for rail in v.borrow_mut().iter_mut(){rail.sync_sidebar();});
}
fn overlaps(a:RECT,b:RECT)->bool{
    a.left<b.right && b.left<a.right && a.top<b.bottom && b.top<a.bottom
}
const MARK:windows::core::PCWSTR=w!("MacDock.Stage.v1.parked");
thread_local! {static RAILS:RefCell<Vec<Rail>>=const{RefCell::new(Vec::new())};}
pub fn enabled()->bool {RAILS.with(|v|v.try_borrow().is_ok_and(|v|!v.is_empty()))}
fn rect(x:i32,y:i32,w:i32,h:i32)->RECT {RECT{left:x,top:y,right:x+w,bottom:y+h}}
fn width(r:RECT)->i32{r.right-r.left}
fn height(r:RECT)->i32{r.bottom-r.top}
fn cursor()->POINT{let mut p=POINT::default();unsafe{let _=GetCursorPos(&mut p);}p}
fn local(mut r:RECT,s:RECT)->RECT {r.left-=s.left;r.right-=s.left;r.top-=s.top;r.bottom-=s.top;r}
fn contains(r:RECT,p:POINT)->bool{p.x>=r.left&&p.x<r.right&&p.y>=r.top&&p.y<r.bottom}

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
struct Id(HWND,u32);
impl Id {
    fn valid(self)->bool {self.1!=0 && shell::window_pid(self.0)==self.1}
    fn marked(self)->bool {self.valid() && unsafe{GetPropW(self.0,MARK).0 as usize==self.1 as usize}}
    fn park(self) {
        unsafe{
            if !self.valid() || IsIconic(self.0).as_bool() || !eligible(self.0){return;}
            // The property dies with this HWND. A reused handle cannot inherit the marker.
            if SetPropW(self.0,MARK,HANDLE(self.1 as usize as *mut _)).is_ok() {
                if !ShowWindowAsync(self.0,SW_SHOWMINNOACTIVE).as_bool(){let _=RemovePropW(self.0,MARK);}
            }
        }
    }
    fn release(self) {
        if !self.marked(){return;}
        unsafe{
            // Queue even if the preceding async minimize hasn't reached the other UI thread.
            let _=RemovePropW(self.0,MARK);
            let _=ShowWindowAsync(self.0,SW_SHOWNOACTIVATE);
        }
    }
}
unsafe fn eligible(h:HWND)->bool{
    let ex=GetWindowLongW(h,GWL_EXSTYLE) as u32;
    ex&(WS_EX_TOPMOST|WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE).0==0
        && GetWindowLongW(h,GWL_STYLE) as u32 & WS_MINIMIZEBOX.0!=0
        && GetWindow(h,GW_OWNER).map_or(true,|o|o.is_invalid())
        && IsWindowVisible(h).as_bool() && IsWindowEnabled(h).as_bool() && !IsHungAppWindow(h).as_bool()
}
pub fn recover(){
    unsafe extern "system" fn visit(h:HWND,_:LPARAM)->BOOL {
        let pid=GetPropW(h,MARK).0 as usize;
        if pid!=0 && pid<=u32::MAX as usize {Id(h,pid as u32).release();}
        true.into()
    }
    unsafe{let _=EnumWindows(Some(visit),LPARAM(0));}
}
pub fn parked(h:HWND)->bool {
    let pid=unsafe{GetPropW(h,MARK)}.0 as usize;
    pid!=0 && pid==shell::window_pid(h) as usize
}
#[derive(Clone)]
struct Entry{id:Id,bounds:RECT,title:String,app:String,layout:Option<WINDOWPLACEMENT>}
impl Entry {
    fn remember(&mut self){
        if !self.id.valid() || self.id.marked(){return;}
        unsafe{
            if IsIconic(self.id.0).as_bool(){return;}
            let mut place=WINDOWPLACEMENT{length:std::mem::size_of::<WINDOWPLACEMENT>() as u32,..Default::default()};
            if GetWindowPlacement(self.id.0,&mut place).is_ok(){self.layout=Some(place);}
            let mut r=RECT::default();
            if GetWindowRect(self.id.0,&mut r).is_ok(){self.bounds=r;}
        }
    }
    fn restore(&self){
        if !self.id.marked(){return;}
        // Leave a window restored by the user alone. Only repair drift in a
        // parked window, retaining Win32's normal placement and maximize flag.
        unsafe{
            if let Some(saved)=self.layout.filter(|_|IsIconic(self.id.0).as_bool()){
                let mut now=WINDOWPLACEMENT{length:saved.length,..Default::default()};
                if GetWindowPlacement(self.id.0,&mut now).is_ok() &&
                   (now.rcNormalPosition!=saved.rcNormalPosition ||
                    ((now.flags.0 & WPF_RESTORETOMAXIMIZED.0)!=0)!=(saved.showCmd==SW_SHOWMAXIMIZED.0 as u32)){
                    now.rcNormalPosition=saved.rcNormalPosition;
                    now.flags=WPF_ASYNCWINDOWPLACEMENT;
                    now.showCmd=if saved.showCmd==SW_SHOWMAXIMIZED.0 as u32{saved.showCmd}else{SW_SHOWNOACTIVATE.0 as u32};
                    if SetWindowPlacement(self.id.0,&now).is_ok(){
                        let _=RemovePropW(self.id.0,MARK);return;
                    }
                }
            }
        }
        self.id.release();
    }
}
type Group=Vec<Entry>;
fn reconcile(groups:&mut Vec<Group>, mut list:Vec<Entry>){
    for group in groups.iter_mut(){
        group.retain_mut(|e|{
            let Some(i)=list.iter().position(|a|a.id==e.id) else{return false};
            let mut fresh=list.remove(i);
            fresh.layout=e.layout;
            *e=fresh;
            true
        });
    }
    groups.retain(|g|!g.is_empty());
    // Only attach new members. Explicit splits and mixed-app groups survive scans.
    for e in list{
        if let Some(group)=groups.iter_mut().find(|g|g.iter().any(|v|v.app==e.app)){
            group.push(e);
        }else{groups.push(vec![e]);}
    }
}
fn select(groups:&mut Vec<Group>,id:Id,join:bool)->bool{
    let Some(i)=groups.iter().position(|g|g.iter().any(|e|e.id==id)) else{return false};
    let mut g=groups.remove(i);
    let j=g.iter().position(|e|e.id==id).unwrap();
    g.rotate_left(j);
    if join && i!=0 {g.append(&mut groups[0]);groups[0]=g;}
    else {groups.insert(0,g);}
    true
}
fn split(groups:&mut Vec<Group>,id:Id)->bool{
    for g in groups.iter_mut(){
        if g.len()<2 {continue;}
        if let Some(i)=g.iter().position(|e|e.id==id) {
            let moved=g.remove(i);
            groups.insert(1,vec![moved]);
            return true;
        }
    }
    false
}

struct Thumb(isize);
impl Drop for Thumb{fn drop(&mut self){unsafe{let _=DwmUnregisterThumbnail(self.0);}}}
impl Thumb {
    fn new(host:HWND,e:&Entry)->Option<Self>{
        if ICONS_ONLY.get() || !e.id.valid() || host==e.id.0 || width(e.bounds)<=0 || height(e.bounds)<=0{return None;}
        let t=unsafe{DwmRegisterThumbnail(host,e.id.0)}.ok().filter(|&n|n!=0).map(Self)?;
        e.id.valid().then_some(t)
    }
    fn show(&self,r:RECT,opacity:u8)->bool{
        if width(r)<1 || height(r)<1{return false;}
        let props=DWM_THUMBNAIL_PROPERTIES{dwFlags:13,rcDestination:r,opacity,fVisible:true.into(),..Default::default()};
        unsafe{DwmUpdateThumbnailProperties(self.0,&props).is_ok()}
    }
}
fn tween(a:RECT,b:RECT,t:f32)->RECT{
    // Smooth acceleration, a longer braking phase and exact endpoints.
    let t=t.clamp(0.,1.);
    let k=t*t*(6.-8.*t+3.*t*t);
    let m=|x,y| (x as f32+(y-x) as f32*k).round() as i32;
    rect(m(a.left,b.left),m(a.top,b.top),m(width(a),width(b)),m(height(a),height(b)))
}
// Only public DWM thumbnails. Never call a private dwmapi ordinal on first hover.
const BANDS:usize=14;
#[derive(Default)]
struct Scroll{at:f32,goal:f32,velocity:f32}
impl Scroll{
    fn wheel(&mut self,delta:i16,count:usize){
        self.goal=(self.goal-delta as f32/120.).clamp(0.,count.saturating_sub(1) as f32);
    }
    fn step(&mut self,dt:f32,snap:bool)->bool{
        let x=self.at-self.goal;
        let j=self.velocity+19.*x;
        let d=(-19.*dt).exp();
        self.at=self.goal+(x+j*dt)*d;
        self.velocity=(self.velocity-19.*j*dt)*d;
        if snap || ((self.at-self.goal).abs()<0.002 && self.velocity.abs()<0.05){
            self.at=self.goal;self.velocity=0.;false
        }else{true}
    }
}

#[test]
fn scroll_reversal_across_refresh_rates(){
    for hz in [60,120,144,165,240] {
        let mut s=Scroll::default();
        let dt=1./hz as f32;
        s.wheel(-240,5);
        for _ in 0..hz/10 {s.step(dt,false);}
        let prior=(s.at,s.velocity);
        s.wheel(240,5);
        assert_eq!(prior,(s.at,s.velocity));
        for _ in 0..hz {s.step(dt,false);assert!((0.0..=2.0).contains(&s.at));}
        assert_eq!((s.at,s.velocity),(0.,0.));
        s.wheel(-120,5);assert!(!s.step(dt,true));assert_eq!(s.at,1.);
    }
}
/// A failed registration still occupies its original slot. The DWM handle and
/// source identity always move together, even if another window closes mid-frame.
struct Fan {id:Id,parts:Vec<Thumb>,source:(i32,i32),last:Option<(RECT,u8,u8)>}
impl Fan {
    fn new(host:HWND,e:&Entry,wide:bool)->Self{
        let mut fan=Self{id:e.id,parts:vec![],source:(0,0),last:None};
        let Some(first)=Thumb::new(host,e) else{return fan};
        let source=unsafe{DwmQueryThumbnailSourceSize(first.0)}.ok();
        fan.source=source.map_or((0,0),|s|(s.cx,s.cy));
        fan.parts.push(first);
        // Use a continuous live DWM surface for landscape. Preserve the
        // perspective bands on portrait monitors when the source permits it.
        if !wide && fan.source.0>=120 && fan.source.1>=60 {
            for _ in 1..BANDS{
                if let Some(t)=Thumb::new(host,e){fan.parts.push(t)}else{fan.parts.truncate(1);break;}
            }
        }
        fan
    }
    fn show(&mut self,r:RECT,lean:f32,opacity:u8)->bool{
        if self.parts.is_empty(){return false;}
        if !self.id.valid(){self.parts.clear();return false;}
        let key=(r,(lean*255.).round() as u8,opacity);
        if self.last==Some(key){return true;}
        let ok=if self.parts.len()==1{
            self.parts[0].show(r,opacity)
        }else{
            self.parts.iter().enumerate().all(|(i,t)|{
                let (src,dst)=band(r,self.source,i,lean);
                if width(src)<=0 || height(src)<=0 || width(dst)<=0 || height(dst)<=0{return false;}
                let p=DWM_THUMBNAIL_PROPERTIES{dwFlags:15,rcDestination:dst,rcSource:src,
                    opacity,fVisible:true.into(),..Default::default()};
                unsafe{DwmUpdateThumbnailProperties(t.0,&p).is_ok()}
            })
        };
        if ok{self.last=Some(key);}else{self.parts.clear();self.last=None;}
        ok
    }
}
fn sync_previews(thumbs:&mut Vec<Fan>,host:HWND,entries:&[Group],wide:bool){
    let visible=entries.iter().filter_map(|group|group.first());
    if thumbs.iter().map(|t|t.id).eq(visible.clone().map(|e|e.id)){return;}
    let mut old=std::mem::take(thumbs);
    thumbs.reserve(entries.len());
    for e in visible{
        let fan=match old.iter().position(|t|t.id==e.id){
            Some(i)=>old.swap_remove(i),
            None=>Fan::new(host,e,wide),
        };
        thumbs.push(fan);
    }
}

fn band(r:RECT,size:(i32,i32),i:usize,lean:f32)->(RECT,RECT){
    let edge=|j:usize|{
        let f=j as f32/BANDS as f32;
        let q=f/(1.+(1.-f)*lean*0.32);
        ((size.0 as f32*f).round() as i32,r.left+(width(r) as f32*q).round() as i32)
    };
    let (a,x)=edge(i);
    let (b,y)=edge(i+1);
    let trim=(height(r) as f32*0.105*lean*(1.-(i as f32+0.5)/BANDS as f32)).round() as i32;
    (rect(a,0,b-a,size.1),rect(x,r.top+trim,y-x,height(r)-2*trim))
}
#[derive(Default)]
struct Spring {v:f32,speed:f32}
impl Spring{
    fn step(&mut self,on:bool,dt:f32,snap:bool)->bool{
        let target=if on{1.}else{0.};
        let dx=self.v-target;
        let j=self.speed+24.*dx;
        let a=(-24.*dt).exp();
        self.v=target+(dx+j*dt)*a;
        self.speed=(self.speed-24.*j*dt)*a;
        if snap || ((self.v-target).abs()<0.003 && self.speed.abs()<0.08){
            self.v=target;self.speed=0.;false
        }else{true}
    }
}
fn fit(slot:RECT,bounds:RECT)->RECT{
    let ratio=(width(slot) as f32/width(bounds).max(1) as f32)
        .min(height(slot) as f32/height(bounds).max(1) as f32);
    let h=(height(bounds) as f32*ratio).round() as i32;
    rect(slot.left,slot.top+(height(slot)-h)/2,(width(bounds) as f32*ratio).round() as i32,h)
}
const TRAVEL:f32=0.310;
// A live DWM thumbnail also mirrors blank frames from a restoring app.
// Retain only the composited destination pixels during this handoff.
struct Still(HWND);
impl Drop for Still{
    fn drop(&mut self){unsafe{let _=DestroyWindow(self.0);}}
}
// Read back only the destination rectangle. Never wait on a driver or
// transfer an HDC between threads. Dropping the receiver cancels delivery.
struct Handoff {
    start:Instant,
    pixels:std::sync::mpsc::Receiver<(i32,i32,u32,u32,Vec<u8>)>,
}
impl Handoff {
    unsafe fn begin(host:HWND,dest:RECT)->Option<Self>{
        #[link(name="user32")]
        extern "system" {
            fn GetThreadDesktop(id:u32)->isize;
            fn SetThreadDesktop(desktop:isize)->i32;
        }
        let desktop=GetThreadDesktop(windows::Win32::System::Threading::GetCurrentThreadId());
        let mut bounds=RECT::default();
        GetWindowRect(host,&mut bounds).ok()?;
        let left=dest.left.max(0);
        let top=dest.top.max(0);
        let w=dest.right.min(width(bounds))-left;
        let h=dest.bottom.min(height(bounds))-top;
        if desktop==0 || w<32 || h<32 || w as i64*h as i64>4_194_304{return None;}
        let (x,y)=(bounds.left+left,bounds.top+top);
        static READING:AtomicBool=AtomicBool::new(false);
        struct Guard;
        impl Drop for Guard {fn drop(&mut self){READING.store(false,Ordering::Release);}}
        if READING.swap(true,Ordering::AcqRel){return None;}
        let guard=Guard;
        let (tx,pixels)=std::sync::mpsc::channel();
        let start=Instant::now();
        let owner=host.0 as isize;
        std::thread::Builder::new().name("stage-handoff".into()).spawn(move||{
            use windows::Win32::Graphics::Gdi::*;
            let _guard=guard;
            if SetThreadDesktop(desktop)==0{return;}
            let _=DwmFlush();
            if start.elapsed().as_millis()>40 || !IsWindowVisible(HWND(owner as *mut _)).as_bool(){return;}
            let Some(mut sf)=gfx::Surface::new(w as u32,h as u32) else{return;};
            let dc=GetDC(HWND::default());
            if dc.is_invalid(){return;}
            let result=BitBlt(sf.dc(),0,0,w,h,dc,x,y,SRCCOPY|CAPTUREBLT);
            ReleaseDC(HWND::default(),dc);
            if result.is_err(){return;}
            let _=GdiFlush();
            if start.elapsed().as_millis()>48{return;}
            let mut data=sf.bytes().to_vec();
            drop(sf);
            for px in data.chunks_exact_mut(4){px[3]=255;}
            let _=tx.send((x,y,w as u32,h as u32,data));
        }).ok()?;
        Some(Self{start,pixels})
    }
}
impl Still{
    unsafe fn present(host:HWND,(x,y,w,h,data):(i32,i32,u32,u32,Vec<u8>))->Option<Self>{
        let mut sf=gfx::Surface::new(w,h)?;
        sf.bytes().copy_from_slice(&data);
        drop(data);
        let (w,h)=(w as i32,h as i32);
        let layer=Self(CreateWindowExW(WS_EX_LAYERED|WS_EX_TOPMOST|WS_EX_TRANSPARENT|WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE,
            w!("STATIC"),w!("Stage handoff"),WS_POPUP,x,y,w,h,host,None,GetModuleHandleW(None).ok()?,None).ok()?);
        sf.present(layer.0,x,y);
        let _=ShowWindow(layer.0,SW_SHOWNOACTIVATE);
        Some(layer)
    }
}
struct Flight{
    handoff:Option<Handoff>,
    host:HWND,tracks:Vec<(Thumb,Id,RECT,RECT)>,start:Instant,
    displayed:std::cell::Cell<f32>,
    pending:Option<(Id,bool)>,landed:Option<Instant>,outgoing:Option<Id>,
    priming:bool,restoring:Option<Instant>,still:Option<Still>,arrived:bool,
}
impl Drop for Flight{fn drop(&mut self){self.still=None;self.tracks.clear();unsafe{let _=DestroyWindow(self.host);}}}
impl Flight{
    fn sweep(s:RECT,group:&Group,back:bool)->Option<Self>{
        if ICONS_ONLY.get() || !crate::flyout::motion(){return None;}
        let mut f=Self::host(s)?;
        for e in group.iter().rev().take(6){
            let Some(t)=Thumb::new(f.host,e) else{continue;};
            let a=local(e.bounds,s);
            let x=if a.left+a.right<=width(s){-width(a)}else{width(s)};
            let b=rect(x,a.top,width(a),height(a));
            let (start,end)=if back{(b,a)}else{(a,b)};
            f.tracks.push((t,e.id,start,end));
        }
        if f.tracks.is_empty(){return None;}
        f.step();
        unsafe{let _=ShowWindow(f.host,SW_SHOWNOACTIVATE);}
        Some(f)
    }
    fn start(s:RECT,from:RECT,to:RECT,out:Option<&Entry>,incoming:&Entry,previous:Option<&Self>)->Option<Self>{
        if ICONS_ONLY.get() || !crate::flyout::motion() {return None;}
        unsafe{
            let mut f=Self::host(s)?;
            let host=f.host;
            if let Some(e)=out {
                if let Some(t)=Thumb::new(host,e){f.outgoing=Some(e.id);f.tracks.push((t,e.id,local(e.bounds,s),fit(to,e.bounds)));}
            }
            let t=Thumb::new(host,incoming)?;
            f.tracks.push((t,incoming.id,fit(from,incoming.bounds),local(incoming.bounds,s)));
            // Rebase both tracks before the host becomes visible. The previous
            // timer may not have drawn its next frame yet.
            if let Some(prev)=previous {f.resume(prev);}
            f.start=Instant::now();
            f.step();
            let _=ShowWindow(host,SW_SHOWNOACTIVATE);
            Some(f)
        }
    }
    // Rapid switches stay on the same monitor. Keep the existing DWM host
    // alive and rebase from the last displayed frame, not from wall time.
    fn redirect(&mut self,screen:RECT,from:RECT,to:RECT,out:Option<&Entry>,incoming:&Entry)->bool {
        if !crate::flyout::motion() || self.still.is_some() || self.landed.is_some() {return false;}
        let mut bounds=RECT::default();
        if unsafe{GetWindowRect(self.host,&mut bounds)}.is_err() || bounds!=screen {return false;}
        let current=|id:Id,default:RECT|self.tracks.iter().find(|v|v.1==id)
            .map_or(default,|v|tween(v.2,v.3,self.displayed.get()));
        let mut next=Vec::with_capacity(2);
        let outgoing=out.and_then(|e|{
            let thumb=Thumb::new(self.host,e)?;
            next.push((thumb,e.id,current(e.id,local(e.bounds,screen)),fit(to,e.bounds)));
            Some(e.id)
        });
        let Some(thumb)=Thumb::new(self.host,incoming) else{return false;};
        next.push((thumb,incoming.id,current(incoming.id,fit(from,incoming.bounds)),local(incoming.bounds,screen)));
        let old=std::mem::replace(&mut self.tracks,next);
        self.outgoing=outgoing;
        self.start=Instant::now();
        self.arrived=false;
        self.handoff=None;
        self.restoring=None;
        self.pending=None;
        self.priming=false;
        self.step();
        drop(old);
        true
    }
    fn host(s:RECT)->Option<Self>{
        unsafe{
            let host=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP|WS_EX_LAYERED|WS_EX_TOPMOST|WS_EX_TRANSPARENT|WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE,
                w!("STATIC"),w!("Stage motion"),WS_POPUP,s.left,s.top,width(s),height(s),None,None,GetModuleHandleW(None).ok()?,None).ok()?;
            let f=Self{host,handoff:None,tracks:Vec::new(),start:Instant::now(),displayed:Default::default(),pending:None,landed:None,outgoing:None,priming:false,restoring:None,still:None,arrived:false};
            SetLayeredWindowAttributes(host,COLORREF(0),255,LWA_ALPHA).ok()?;
            Some(f)
        }
    }
    fn progress(&self)->f32{(self.start.elapsed().as_secs_f32()/TRAVEL).min(1.)}
    fn step(&self)->bool{
        let t=if self.priming{0.}else{self.progress()};
        self.displayed.set(t);
        let fade=self.landed.map_or(1.,|at|{
            let hold=if self.still.is_some(){0.056}else{0.024};
            let t=((at.elapsed().as_secs_f32()-hold)/0.072).clamp(0.,1.);
            1.-t*t*(3.-2.*t)
        });
        if let Some(ref still)=self.still{
            gfx::set_alpha(still.0,(fade*255.).round() as u8);
        }
        for (thumb,id,a,b) in &self.tracks{
            if !id.valid(){continue;}
            let leaving=self.outgoing==Some(*id);
            let opacity=if leaving{((1.-t)*3.5).min(1.)}else{fade};
            thumb.show(tween(*a,*b,t),(255.*opacity).round() as u8);
        }
        t<1. || (self.landed.is_some() && fade>0.)
    }
    fn resume(&mut self,prev:&Self){
        let t=prev.displayed.get();
        for (_,id,start,_) in &mut self.tracks{
            if let Some((_,_,a,b))=prev.tracks.iter().find(|v|v.1==*id){
                *start=tween(*a,*b,t);
            }
        }
    }
}

// Row coordinates are relative to the screen centre, so a count change
// doesn't move the surviving cards when the host is recentered.
#[derive(Clone,Copy,Default)]
struct RowMotion{
    ids:[Option<Id>;LIMIT],
    from:[f32;LIMIT],offset:[f32;LIMIT],
    opacity:[f32;LIMIT],initial:[f32;LIMIT],
    start:Option<Instant>,
}
impl RowMotion{
    fn update(&mut self,ids:[Option<Id>;LIMIT],now:Instant,animate:bool,lift:&mut [Spring;LIMIT]){
        let n=ids.iter().flatten().count();
        if !animate || n==0 || self.ids[0].is_none(){
            *self=Self{ids,opacity:[1.;LIMIT],..Default::default()};
            return;
        }
        if ids!=self.ids{
            let prev=*self;
            let shift=(n as f32-prev.ids.iter().flatten().count() as f32)*0.5;
            let old=std::mem::take(lift);
            *self=Self{ids,start:Some(now),..Default::default()};
            for i in 0..n{
                if let Some(j)=prev.ids.iter().position(|v|*v==ids[i]){
                    self.from[i]=j as f32-i as f32+shift+prev.offset[j];
                    self.initial[i]=prev.opacity[j];
                    lift[i]=Spring{v:old[j].v,speed:old[j].speed};
                }else{
                    self.from[i]=if i==0{-0.18}else{0.18};
                }
            }
        }
        let Some(start)=self.start else{return;};
        let elapsed=now.saturating_duration_since(start).as_secs_f32();
        let mut moving=false;
        for i in 0..n{
            // The row nearest the gap moves first, followed by its neighbours.
            let delay=if self.from[i]<0.{(n-1-i) as f32}else{i as f32}*0.014;
            let t=((elapsed-delay)/0.285).clamp(0.,1.);
            let k=t*t*(3.-2.*t);
            self.offset[i]=self.from[i]*(1.-k);
            self.opacity[i]=self.initial[i]+(1.-self.initial[i])*k;
            moving|=t<1.;
        }
        if !moving{self.start=None;}
    }
}
struct Rail{
    shell:shell::Shell,first:usize,full_owner:Option<Id>,expanded:bool,spread:Spring,scroll:Scroll,
    host:HWND, overlay:Option<HWND>, badge_buf:Option<gfx::Surface>, screen:RECT, scale:f32, area:RECT, groups:Vec<Group>, thumbs:Vec<Fan>,
    rows:RowMotion,scratch:Option<gfx::Surface>,
    reveal:Spring, lift:[Spring;LIMIT], tick:Instant, closing:bool,
    icons:Vec<(Id,Option<tiny_skia::Pixmap>)>,page:usize,visible:usize,hot:Option<usize>,drag:Option<(Id,POINT)>,
    probe:guard::Probe,
    peek:Option<Id>,open:bool,blocked:bool,engaged:bool,flight:Option<Flight>,follow:Option<Id>,
}
impl Drop for Rail{
    fn drop(&mut self){
        self.thumbs.clear();self.flight=None; if let Some(o)=self.overlay.take(){unsafe{let _=DestroyWindow(o);}}
        unsafe{let _=DestroyWindow(self.host);}
    }
}
unsafe extern "system" fn proc(h:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT{
    match msg {
        WM_MOUSEACTIVATE=>return LRESULT(MA_NOACTIVATE as isize),
        crate::genie::WM_HOOK_DOWN|crate::genie::WM_STAGE_UP=>{
            crate::push(crate::Ev::StageTap(wp.0 as i32,lp.0 as i32,msg==crate::genie::WM_HOOK_DOWN));
            return LRESULT(0);
        }
        WALLPAPER|WM_MOUSEMOVE|WM_LBUTTONDOWN|WM_LBUTTONUP|WM_RBUTTONUP|WM_MOUSEWHEEL|WM_TIMER|WM_CAPTURECHANGED|0x02a3=>{
            // Keep the position from delivery, even if the pointer has moved by dispatch.
            let point=match msg {
                WM_LBUTTONDOWN|WM_LBUTTONUP|WM_RBUTTONUP|WM_MOUSEWHEEL=>{
                    let mut p=POINT{x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32};
                    if msg!=WM_MOUSEWHEEL && !windows::Win32::Graphics::Gdi::ClientToScreen(h,&mut p).as_bool(){return LRESULT(0);}
                    Some(p)
                }
                _=>None,
            };
            crate::push(crate::Ev::Stage(h,msg,wp.0,point));return LRESULT(0)
        }
        _=>{}
    }
    DefWindowProcW(h,msg,wp,lp)
}
fn timer(h:HWND,id:usize,ms:u32){unsafe{SetTimer(h,id,ms,None);}}
fn cancel(h:HWND,id:usize){unsafe{let _=KillTimer(h,id);}}
impl Rail {
    fn new(d:display::Display)->Option<Self>{
        if !d.scale.is_finite() || d.scale<=0. || width(d.rect)<64 || height(d.rect)<64{return None;}
        unsafe{
            let class=w!("MacDockStageEdge");
            let instance=GetModuleHandleW(None).ok()?;
            let wc=WNDCLASSW{hInstance:instance.into(),lpszClassName:class,lpfnWndProc:Some(proc),
                hCursor:LoadCursorW(None,IDC_ARROW).ok()?,..Default::default()};
            RegisterClassW(&wc);
            let host=CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TOPMOST|WS_EX_LAYERED,class,
                w!("台前调度"),WS_POPUP,0,0,1,1,None,None,instance,None).ok()?;
            let mut r=Self{probe:guard::Probe::default(),shell:shell::Shell::default(),first:0,full_owner:None,expanded:false,spread:Spring::default(),scroll:Scroll::default(),host,overlay:None,badge_buf:None,screen:d.rect,area:d.rect,scale:(d.scale as f32).clamp(0.8,2.5),groups:vec![],
                thumbs:vec![],rows:RowMotion::default(),scratch:None,reveal:Spring::default(),lift:Default::default(),tick:Instant::now(),closing:false,icons:vec![],page:0,visible:0,hot:None,drag:None,peek:None,open:false,blocked:false,engaged:false,flight:None,follow:None};
            r.collapse();
            Some(r)
        }
    }
    fn px(&self,v:f32)->i32{(self.scale*v).round() as i32}
    fn collapse(&mut self){
        if let Some(o)=self.overlay.take(){unsafe{let _=DestroyWindow(o);}}
        self.thumbs.clear();self.visible=0;self.first=0;self.scroll=Scroll::default();self.badge_buf=None;self.spread=Spring::default();self.expanded=false;self.open=false;self.hot=None;self.drag=None;self.icons.clear();self.page=0;
        self.scratch=None;
        self.rows=RowMotion::default();self.reveal=Spring::default();self.lift=Default::default();self.closing=false;
        for t in [CLOSE,EDGE,REVEAL]{cancel(self.host,t);}
        self.area=rect(self.screen.left+inset(self.screen),self.screen.top+height(self.screen)/4,self.px(4.).max(3),height(self.screen)/2);
        if self.blocked {unsafe{let _=ShowWindow(self.host,SW_HIDE);}return;}
        if let Some(mut sf)=gfx::Surface::new(width(self.area) as u32,height(self.area) as u32){
            sf.bytes().fill(1);
            let h=height(self.area);
            crate::overview::panel(&mut sf.pixmap(),rect(0,h/2-self.px(26.),width(self.area),self.px(52.)),2.,[222,237,255,117]);
            sf.present(self.host,self.area.left,self.area.top);
            unsafe{let _=ShowWindow(self.host,SW_SHOWNOACTIVATE);}
        }
    }
    fn scan(&mut self){
        if self.pending().is_some(){return;}
        let mut found=Vec::new();
        for a in self.shell.app_windows(){
            let id=Id(a.hwnd,a.pid);
            let mut bounds=RECT::default();
            unsafe{
                if !eligible(a.hwnd){continue;}
                if IsIconic(a.hwnd).as_bool(){
                    if !id.marked(){continue;}
                    let Some(e)=self.groups.iter().flatten().find(|e|e.id==id) else{continue};
                    bounds=e.bounds;
                } else if GetWindowRect(a.hwnd,&mut bounds).is_err(){continue;}
            }
            let center=POINT{x:bounds.left+width(bounds)/2,y:bounds.top+height(bounds)/2};
            if width(bounds)<90 || height(bounds)<60 || !contains(self.screen,center){continue;}
            found.push(Entry{id,bounds,app:crate::dock::running_identity(&a),layout:None,title:a.title});
        }
        reconcile(&mut self.groups,found);
        let fg=unsafe{GetForegroundWindow()};
        if let Some(id)=self.groups.iter().flatten().find(|e|e.id.0==fg).map(|e|e.id){select(&mut self.groups,id,false);}
    }

    fn pending(&self)->Option<Id>{self.flight.as_ref()?.pending.map(|v|v.0)}
    fn base(&self)->usize{
        usize::from(self.engaged && self.groups.first().and_then(|g|g.first())
            .is_some_and(|e|self.pending()==Some(e.id) || !e.id.marked()))
    }
    fn available(&self)->usize{self.groups.len()-self.base()}
    // Keep the large host and its DWM surfaces until the return actually settles.
    fn arc(&self)->bool{self.wide() && (self.expanded || self.spread.v>0.)}
    fn fold(&mut self){
        self.hot=None;
        self.expanded=false;
        if self.arc(){
            // Preserve the current anchor when possible. Bring deep pages back
            // into the compact range while the cards are still moving.
            self.scroll.goal=self.scroll.at.min(2.);
        }else{
            self.page=0;
            self.reset_scroll();
        }
    }
    fn begin(&mut self){
        if self.blocked || self.pending().is_some() || crate::desktop_slide::active(){return;}
        self.scan();
        if self.peek.is_none() && !self.groups.is_empty(){self.apply(false);}
        self.sync_sidebar();
    }
    fn compact_width(&self)->i32{
        if self.wide(){self.px(221.*self.unit())}else{self.px(156.)}
    }
    fn room(&self)->bool{
        if !SIDEBAR.get() || self.blocked || !self.engaged || self.available()==0 ||
            crate::desktop_slide::active() || crate::overview::awake(){return false;}
        let h=self.pitch()*self.compact_count() as i32;
        let zone=rect(self.screen.left+inset(self.screen),self.screen.top+(height(self.screen)-h)/2,
            self.compact_width()+self.px(8.),h);
        let obstructs=|hwnd:HWND|unsafe{
            let mut b=RECT::default();
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() ||
                GetWindowRect(hwnd,&mut b).is_err(){return false;}
            if IsZoomed(hwnd).as_bool(){
                return contains(self.screen,POINT{x:b.left+width(b)/2,y:b.top+height(b)/2});
            }
            overlaps(zone,b)
        };
        // Query live geometry only on existing shell events. Parked groups
        // keep their old bounds, which must not obstruct the current group.
        if self.base()==1 && self.groups[0].iter().any(|e|obstructs(e.id.0)){return false;}
        let fg=unsafe{GetForegroundWindow()};
        crate::is_desktop(fg) || shell::window_pid(fg)==std::process::id() || !obstructs(fg)
    }
    fn sync_sidebar(&mut self){
        if self.blocked || self.drag.is_some(){return;}
        if self.room(){
            let dirty=!self.open || self.closing || self.expanded || self.hot.is_some() ||
                self.page!=0 || self.first!=self.base() ||
                !self.thumbs.iter().map(|t|t.id).eq(self.groups.iter().skip(self.base())
                    .take(self.compact_count()).map(|g|g[0].id));
            if !dirty{return;}
            self.fold();self.closing=false;
            self.open=true;
            cancel(self.host,CLOSE);
            self.animate();
        }else if self.open && !self.closing{
            self.fold();self.closing=true;self.animate();
        }
    }
    fn outside(&self,p:POINT)->bool{
        !contains(self.area,p) || (self.wide() && unsafe{WindowFromPoint(p)}!=self.host)
    }
    fn block(&mut self,blocked:bool){
        if self.blocked==blocked{return;}
        self.blocked=blocked;self.flight=None;self.follow=None;
        for t in [MOTION,FOLLOW,START,RETURN,SETTLE]{cancel(self.host,t);}
        self.collapse();
        if !blocked{timer(self.host,START,150);}
    }
    fn wide(&self)->bool{width(self.screen)>height(self.screen)}
    fn unit(&self)->f32{(height(self.screen) as f32/self.scale/980.).clamp(0.77,1.24)}
    fn arc_scale(&self)->f32{(height(self.screen) as f32/1080.).min(width(self.screen) as f32/1480.).min(1.55)}
    fn arc_h(&self)->i32{(986.*self.arc_scale()).round() as i32}
    fn distance(&self,i:usize)->f32{self.page as f32+i as f32-self.scroll.at}
    fn compact_count(&self)->usize{
        self.available().min(((height(self.screen)-self.px(130.))/self.pitch()).clamp(1,4) as usize)
    }
    fn pitch(&self)->i32{if self.wide(){self.px(150.*self.unit())}else{self.px(113.)}}
    fn index_before_expand(&self,p:POINT)->usize{
        self.hot.unwrap_or_else(||((p.y-self.area.top).max(0)/self.pitch()) as usize)
    }
    fn visibility(&self,i:usize,id:Id)->f32{
        let mut alpha=(self.reveal.v*(1.+0.07*i as f32)-0.07*i as f32).clamp(0.,1.)*self.rows.opacity[i];
        if self.arc(){
            let start=if i+self.page<self.compact_count(){1.}else{0.};
            let end=((2.5-self.distance(i).abs())*2.).clamp(0.,1.);
            alpha*=start+(end-start)*self.spread.v;
        }
        if let Some(f)=self.flight.as_ref().filter(|f|f.outgoing==Some(id)){
            alpha*=((f.displayed.get()-0.68)/0.26).clamp(0.,1.);
        }
        alpha
    }
    fn index(&self,p:POINT)->Option<usize>{
        if !contains(self.area,p){return None;}
        let x=p.x-self.area.left;
        let y=p.y-self.area.top;
        (0..self.visible).filter_map(|i|{
            let id=self.rows.ids[i]?;
            let r=self.slot(i);
            if self.visibility(i,id)<0.15 || x<r.left-self.px(20.) || x>r.right+self.px(5.) ||
                y<r.top-self.px(4.) || y>r.bottom+self.px(18.) {return None;}
            Some(((y-(r.top+r.bottom)/2).abs(),i))
        }).min().map(|(_,i)|i)
    }
    fn slot(&self,i:usize)->RECT {
        let z=self.lift[i].v;
        let at=(self.reveal.v*(1.+0.07*i as f32)-0.07*i as f32).clamp(0.,1.);
        if self.wide(){
            if !self.arc(){
                let k=self.unit();
                let w=(165.+17.*z)*k;
                let h=(112.+13.*z)*k;
                return rect(self.px((18.+5.*z-(1.-at)*210.)*k),(self.pitch() as f32*(i as f32+self.rows.offset[i])).round() as i32+(self.pitch()-self.px(h))/2,self.px(w),self.px(h));
            }
            let k=self.arc_scale();
            let d=self.distance(i);
            let v=d.abs().min(2.5);
            let f=(1.-v*0.245).max(0.46);
            let w=(396.+14.*z)*f*k;
            let h=(227.+8.*z)*f*k;
            let center=self.arc_h() as f32*0.5+k*d.signum()*(244.*v-24.*v*v+90.*(v-2.).max(0.));
            let left=(26.+96.*(1.-(v*0.5).powi(2)).max(0.)+7.*z-(1.-at)*554.)*k;
            let t=self.spread.v;
            let start_y=self.arc_h() as f32*0.5+self.pitch() as f32*(self.page as f32+i as f32+self.rows.offset[i]+0.5-self.compact_count() as f32*0.5);
            let mix=|a:f32,b:f32|a+(b-a)*t;
            let w=mix(self.px(165.+17.*z) as f32*self.unit(),w);
            let h=mix(self.px(112.+13.*z) as f32*self.unit(),h);
            return rect(mix(self.px((18.+5.*z-(1.-at)*210.)*self.unit()) as f32,left).round() as i32,
                (mix(start_y,center)-h*0.5).round() as i32,w.round() as i32,h.round() as i32);
        }
        let w=111.+z*20.;
        rect(self.px(16.+5.*z-(1.-at)*96.),self.pitch()*i as i32+self.px(16.-6.*z),self.px(w),self.px(72.+12.*z))
    }
    fn show(&mut self){
        if self.blocked{return;}
        self.scan();
        if self.pending().is_none() && self.groups.first().is_some_and(|g|g[0].id.0==unsafe{GetForegroundWindow()}){self.apply(false);}
        self.unfold();
    }
    fn unfold(&mut self){
        self.spread=Spring::default();self.expanded=false;self.closing=false;
        self.open=true;
        self.page=0;
        self.reset_scroll();
        timer(self.host,CLOSE,240);
        self.tick=Instant::now();
        self.animate();
    }
    fn reset_scroll(&mut self){
        let pos=if self.arc() && self.available()>=3{1.}else{0.};
        self.scroll=Scroll{at:pos,goal:pos,velocity:0.};
    }
    fn animate(&mut self){
        if !self.open{return;}
        let elapsed=self.tick.elapsed().as_secs_f32();
        let dt=if elapsed>0.12 {0.012}else{elapsed.min(0.05)};
        self.tick=Instant::now();
        let snap=!crate::flyout::motion();
        let mut more=self.reveal.step(!self.closing,dt*0.86,snap);
        if self.arc(){
            more|=self.scroll.step(dt,snap);
            more|=self.spread.step(self.expanded,dt*if self.expanded{0.88}else{0.79},snap);
            if !self.arc(){
                self.page=0;
                self.reset_scroll();
            }
        }
        for (i,f) in self.lift.iter_mut().enumerate(){
            more|=f.step(!self.closing && self.hot==Some(i),dt*0.87,snap);
        }
        if self.closing && self.reveal.v==0. {
            self.collapse();
            return;
        }
        self.paint();
        if !self.closing && self.drag.is_none() && (self.arc()||self.rows.start.is_some()){
            let next=self.index(cursor());
            if self.hot!=next {self.hot=next;more=true;}
        }
        if more || self.rows.start.is_some(){timer(self.host,REVEAL,15);}else{cancel(self.host,REVEAL);self.scratch=None;}
    }
    fn paint(&mut self){
        if !self.open {return;}
        use crate::overview::{panel,label};
        self.groups.retain(|g|!g.is_empty());
        let base=self.base();self.first=base;let count=self.groups.len().saturating_sub(base);
        let max=if self.wide(){
            let end=count.saturating_sub(1) as f32;
            self.scroll.goal=self.scroll.goal.clamp(0.,end);
            self.scroll.at=self.scroll.at.clamp(0.,end);
            self.page=(self.scroll.at.round() as usize).saturating_sub(2);
            if self.arc(){LIMIT}else{self.compact_count()}
        }else{((height(self.screen)-self.px(164.))/self.pitch()).clamp(1,4) as usize};
        self.visible=count.min(max).min(LIMIT);
        self.page=self.page.min(count.saturating_sub(self.visible));
        let entries=&self.groups[base+self.page..base+self.page+self.visible];
        let ids=std::array::from_fn(|i|entries.get(i).map(|g|g[0].id));
        let glide=self.wide() && !self.closing && self.reveal.v>0.95 &&
            (!self.arc() || !self.expanded) && crate::flyout::motion();
        let was_moving=self.rows.start.is_some();
        self.rows.update(ids,Instant::now(),glide,&mut self.lift);
        if !was_moving && self.rows.start.is_some(){timer(self.host,REVEAL,15);}
        // Keep a bounded set of recently visible icons through row swaps.
        // Do not synchronously fetch the same icon whenever a window returns.
        if self.icons.len()>LIMIT*2 {
            self.icons.retain(|(id,_)|entries.iter().any(|g|g[0].id==*id));
        }
        let wide=self.wide();
        let _probe=self.probe.begin(!entries.is_empty() && !ICONS_ONLY.get());
        sync_previews(&mut self.thumbs,self.host,entries,wide);
        let side=self.px(if wide{(44.*self.unit()).clamp(36.,50.)}else{24.});
        for g in entries {
            let id=g[0].id;
            if self.icons.iter().any(|v|v.0==id) || !id.valid(){continue;}
            let mut icon=0;
            if wide {unsafe{let _=SendMessageTimeoutW(id.0,WM_GETICON,WPARAM(ICON_BIG as usize),LPARAM(0),
                SMTO_ABORTIFHUNG|SMTO_BLOCK,4,Some(&mut icon));}
                if icon==0{icon=unsafe{GetClassLongPtrW(id.0,GCLP_HICON)};}
            }
            if icon==0{icon=unsafe{GetClassLongPtrW(id.0,GCLP_HICONSM)};}
            if icon==0 {icon=unsafe{GetClassLongPtrW(id.0,GCLP_HICON)};}
            if icon==0 {
                unsafe{let _=SendMessageTimeoutW(id.0,WM_GETICON,WPARAM(ICON_SMALL2 as usize),LPARAM(0),
                    SMTO_ABORTIFHUNG|SMTO_BLOCK,4,Some(&mut icon));}
            }
            let size=side as u32;
            let sample=if wide{(size*4).min(192).max(size)}else{size};
            let mut pix=gfx::icon_pixmap(HICON(icon as *mut _),sample);
            if sample>size{
                pix=pix.and_then(|src|{
                    let mut out=tiny_skia::Pixmap::new(size,size)?;
                    gfx::sample_icon(&src,&mut out,0.,0.,size as f32);
                    Some(out)
                });
            }
            // Do not synchronously invoke a third-party shell extension on edge hover.
            // A letter and title remain useful when the HICON is missing or expired.
            self.icons.push((id,pix.or_else(||gfx::monogram(&g[0].title,size))));
        }
        let h=if self.arc(){self.arc_h()}else{self.pitch()*self.visible.max(1) as i32};
        let w=if self.arc(){(564.*self.arc_scale()).ceil() as i32}else{self.compact_width()};
        let badge_w=if self.arc(){(140.*self.arc_scale()) as i32+side}else{self.px(30.*self.unit())+side};
        // DWM composites live previews above the host. Keep application icons on
        // a small click-through owned window, destroyed when the rail folds.
        if wide && self.overlay.is_none(){
            self.overlay=unsafe{CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_LAYERED|WS_EX_TRANSPARENT,
                w!("STATIC"),w!(""),WS_POPUP,0,0,1,1,self.host,None,GetModuleHandleW(None).unwrap_or_default(),None).ok()};
        }
        let mut badges=self.overlay.and_then(|_|self.badge_buf.take().filter(|b|b.w==badge_w as u32 && b.h==h as u32).or_else(||gfx::Surface::new(badge_w as u32,h as u32)));
        if let Some(b)=badges.as_mut(){b.bytes().fill(0);}
        self.area=rect(self.screen.left+inset(self.screen),self.screen.top+(height(self.screen)-h)/2,w,h);
        let Some(mut sf)=self.scratch.take().filter(|s|s.w==w as u32 && s.h==h as u32)
            .or_else(||gfx::Surface::new(w as u32,h as u32)) else{self.collapse();return};
        if self.arc() {
            // Leave the outside of the arc click-through while keeping the
            // approach from the left edge and the gaps between cards navigable.
            let bytes=sf.bytes();
            bytes.fill(0);
            for (y,row) in bytes.chunks_exact_mut(w as usize*4).enumerate(){
                let v=((y as f32/h as f32-0.5)*2.).abs();
                let right=(w as f32*(1.-0.53*v*v)) as usize;
                row[..right*4].fill(1);
            }
        }else{sf.bytes().fill(1);}
        let mut pm=sf.pixmap();
        if !wide && self.page>0 {label(&mut pm,"⌃",w/2,self.px(5.),self.px(12.),w);}
        if count==0 {
            panel(&mut pm,rect(5,h/2-18,w-10,36),16.,[25,29,40,220]);
            label(&mut pm,if crate::i18n::lang()==crate::i18n::Lang::ZhCn{"暂无可调度窗口"}else{"No windows"},w/2,h/2,13,w-14);
        }
        for (i,g) in self.groups.iter().skip(base+self.page).take(self.visible).enumerate(){
            let e=&g[0];
            let r=self.slot(i);
            let z=self.lift[i].v;
            let active=i+self.page==0;
            let lean=if wide{1.-0.58*z}else{1.-0.88*z};
            // One continuous surface keeps window text sharp during the scale and slide.
            let tilt=0.0_f32;
            let depth=0.0_f32;
            let reveal=self.visibility(i,e.id);
            let a=|alpha:f32|(alpha*reveal) as u8;
            let scale=(width(r) as f32/width(e.bounds) as f32).min(height(r) as f32/height(e.bounds) as f32);
            let tw=((width(e.bounds) as f32*scale) as i32).max(if wide{44}else{BANDS as i32});
            let th=((height(e.bounds) as f32*scale) as i32).max(8);
            let dest=rect(if wide{r.left}else{r.left+(width(r)-tw)/2},r.top+(height(r)-th)/2,tw,th);
            let u=self.scale;
            let cut=th as f32*0.105*lean;
            let mut edge=|dx:f32,dy:f32,b:f32,rgb:[u8;3],alpha:f32|{
                let l=dest.left as f32+dx*u-b*u;
                let right=dest.right as f32+dx*u+b*u;
                let t=dest.top as f32+dy*u-b*u;
                let bottom=dest.bottom as f32+dy*u+b*u;
                let mut path=tiny_skia::PathBuilder::new();
                if wide{
                    let k=tilt;
                    let c=th as f32*depth*0.5;
                    let rad=(th.min(tw) as f32*0.052).min(th as f32*0.18).min(tw as f32*0.2);
                    path.move_to(l,t-k+rad);path.quad_to(l,t-k,l+rad,t-k);
                    path.line_to(right-rad,t+k+c);path.quad_to(right,t+k+c,right,t+k+c+rad);
                    path.line_to(right,bottom+k-c-rad);path.quad_to(right,bottom+k-c,right-rad,bottom+k-c);
                    path.line_to(l+rad,bottom-k);path.quad_to(l,bottom-k,l,bottom-k-rad);path.close();
                }else{path.move_to(l,t+cut);path.line_to(right,t);path.line_to(right,bottom);path.line_to(l,bottom-cut);path.close();}
                if let Some(p)=path.finish(){
                    let mut ink=tiny_skia::Paint{anti_alias:true,..Default::default()};
                    ink.set_color_rgba8(rgb[2],rgb[1],rgb[0],a(alpha));
                    pm.fill_path(&p,&ink,tiny_skia::FillRule::Winding,tiny_skia::Transform::identity(),None);
                }
            };
            if wide{for n in (1..=3).rev(){edge(1.,5.,n as f32*3.,[12,10,26],10.+(3-n) as f32*9.);}}
            else{for n in (1..=6).rev(){edge(0.,3.,n as f32*0.95,[0,0,8],9.+(6-n) as f32*3.);}}
            for n in (1..g.len().min(3)).rev(){
                let d=n as f32*(5.+z*1.5);
                edge(d,-d,1.,[230,240,255],135.);
                edge(d,-d,0.,[61,73,94],242.);
            }
            edge(0.,0.,0.95,[226,234,255],if active{208.}else{126.+92.*z});
            edge(0.,0.,0.,if wide{[154,161,174]}else{[31,37,50]},244.);
            if !wide && g.len()>1 {
                let badge=self.px(16.);
                let bx=dest.right+self.px(5.);
                let by=dest.top-self.px(5.);
                panel(&mut pm,rect(bx-badge/2,by-badge/2,badge,badge),8.*u,[35,46,68,a(235.)]);
                if reveal>0.8{label(&mut pm,&g.len().to_string(),bx,by,self.px(10.),badge);}
            }
            let live=if wide && tw>16 && th>16 {
                let pad=(2.*u).round().min(5.) as i32;
                rect(dest.left+pad,dest.top+pad,tw-2*pad,th-2*pad)
            }else{dest};
            let rendered=self.thumbs.get_mut(i).filter(|t|t.id==e.id)
                .is_some_and(|t|t.show(live,lean,a(if active || wide{255.}else{228.+27.*z})));
            if !rendered && reveal>0.08{
                // Hung/closed windows, inaccessible DWM thumbnails and the
                // icons-only compatibility setting all share the same card.
                let mid=(dest.left+dest.right)/2;
                let cy=(dest.top+dest.bottom)/2;
                panel(&mut pm,dest,(th.min(tw) as f32*0.12).min(14.*u),[51,68,97,a(250.)]);
                if reveal>0.6 && th>self.px(25.) && tw>self.px(36.){
                    label(&mut pm,&e.title,mid,cy,self.px(if wide{12.}else{10.}),tw-self.px(12.));
                }
            }
            if wide {
                let y=dest.bottom-tilt.round() as i32-side*3/4;
                if let Some(icon)=self.icons.iter().find(|v|v.0==e.id).and_then(|v|v.1.as_ref()){
                    let ink=tiny_skia::PixmapPaint{opacity:reveal,..Default::default()};
                    if let Some(b)=badges.as_mut(){
                        b.pixmap().draw_pixmap(dest.left-side/4,y,icon.as_ref(),&ink,tiny_skia::Transform::identity(),None);
                    }else{pm.draw_pixmap(dest.left,y,icon.as_ref(),&ink,tiny_skia::Transform::identity(),None);}
                }
                continue;
            }
            let cy=dest.bottom+self.px(6.);
            let cx=dest.left+self.px(5.);
            if let Some(icon)=self.icons.iter().find(|v|v.0==e.id).and_then(|v|v.1.as_ref()){
                pm.draw_pixmap(cx-side/2,cy-side/2,icon.as_ref(),&tiny_skia::PixmapPaint{opacity:reveal,..Default::default()},tiny_skia::Transform::identity(),None);
            }else{
                panel(&mut pm,rect(cx-side/2,cy-side/2,side,side),7.*u,[60,119,222,a(250.)]);
                panel(&mut pm,rect(cx-self.px(6.),cy-self.px(5.),self.px(12.),self.px(10.)),2.*u,[246,248,255,a(255.)]);
            }
            if active {panel(&mut pm,rect(cx-self.px(2.),cy+side/2+self.px(2.),self.px(4.),self.px(4.)),2.*u,[250,252,255,a(245.)]);}
            if z>0.35 && reveal>0.85 {
                let x=cx+side/2+self.px(4.);
                let limit=(dest.right-x).max(self.px(42.)).min(w-x-2).max(1);
                let fade=((z-0.35)/0.65).clamp(0.,1.);
                let y=cy+self.px(5.+3.*(1.-fade));
                panel(&mut pm,rect(x,y-self.px(9.),limit,self.px(18.)),9.*u,[15,18,27,a(207.*fade)]);
                if fade>0.45 {label(&mut pm,&e.title,x+limit/2,y,self.px(10.),limit-self.px(6.));}
            }
        }
        if !wide && self.page+self.visible<count {label(&mut pm,"⌄",w/2,h-self.px(6.),self.px(12.),w);}
        sf.present(self.host,self.area.left,self.area.top);
        if let (Some(o),Some(b))=(self.overlay,badges){
            b.present(o,self.area.left,self.area.top);
            self.badge_buf=Some(b);
            unsafe{if !IsWindowVisible(o).as_bool(){let _=ShowWindow(o,SW_SHOWNOACTIVATE);}}
        }
        if self.rows.start.is_some() || self.spread.speed!=0. || self.scroll.velocity!=0. || self.reveal.speed!=0. || self.lift.iter().any(|l|l.speed!=0.) {self.scratch=Some(sf);}
        unsafe{let _=ShowWindow(self.host,SW_SHOWNOACTIVATE);}
    }
    fn wallpaper(&mut self,focus:bool){
        if self.blocked || !self.engaged || self.drag.is_some() || self.pending().is_some(){return;}
        self.follow=None;
        for t in [FOLLOW,RETURN,START]{cancel(self.host,t);}
        timer(self.host,SETTLE,120);
        if let Some(id)=self.peek.take(){
            if id.marked() && select(&mut self.groups,id,false){
                self.flight=Flight::sweep(self.screen,&self.groups[0],true);
                self.launch(focus);
            }
            return;
        }
        let Some(group)=self.groups.first_mut() else{return;};
        if !group.iter().all(|e|e.id.valid() && !e.id.marked() && unsafe{eligible(e.id.0) && !IsIconic(e.id.0).as_bool()}){return;}
        self.flight=Flight::sweep(self.screen,group,false);
        if self.flight.is_some(){timer(self.host,MOTION,16);}
        for e in group.iter_mut(){e.remember();e.id.park();}
        if group.iter().all(|e|e.id.marked()){self.peek=Some(group[0].id);}
        else{for e in group.iter(){e.restore();}}
    }
    fn apply(&mut self,focus:bool) {
        if self.blocked || self.groups.is_empty() || !self.groups[0][0].id.valid(){return;}
        let active=self.groups[0][0].id;
        if unsafe{IsIconic(active.0).as_bool()} && !active.marked(){return;}
        self.peek=None;
        self.engaged=true;
        for e in self.groups[0].iter().rev(){e.restore();}
        if focus && active.valid(){shell::focus_window(active.0);}
        self.park_background();
    }
    // Keep the selected group parked until its DWM preview reaches the
    // saved bounds. No opacity/style changes to foreign windows.
    fn launch(&mut self,focus:bool){
        cancel(self.host,FOLLOW);self.follow=None;
        let id=self.groups[0][0].id;
        if let Some(f)=self.flight.as_mut().filter(|_|id.marked()){
            f.pending=Some((id,focus));
            f.start=Instant::now();
            if unsafe{SetTimer(self.host,MOTION,12,None)}!=0 {
                self.peek=None;
                // Give the compositor a frame with both the old window and
                // its stationary preview before minimizing the source.
                f.priming=f.outgoing.is_some();
                if !f.priming {self.park_background();}
                self.hot=None;
                self.sync_sidebar();
                return;
            }
        }
        self.flight=None;
        self.apply(focus);
        self.hot=None;self.sync_sidebar();
    }
    fn park_background(&mut self){
        for g in self.groups.iter_mut().skip(1){
            for e in g{
                if unsafe{IsIconic(e.id.0).as_bool()}{continue;}
                e.remember();
                e.id.park();
            }
        }
    }
    fn motion_tick(&mut self){
        let Some(f)=self.flight.as_mut() else{return;};
        if f.priming {
            if f.start.elapsed().as_millis()<16 {
                timer(self.host,MOTION,10);
                return;
            }
            f.priming=false;
            f.start=Instant::now();
            self.park_background();
            timer(self.host,MOTION,12);
            return;
        }
        if let Some(at)=f.restoring{
            if at.elapsed().as_millis()<180 && f.tracks.iter().any(|(_,id,_,_)|
                Some(*id)!=f.outgoing && id.valid() && unsafe{IsIconic(id.0).as_bool()}){
                timer(self.host,MOTION,12);
                return;
            }
            // Restore latency must never consume the crossfade budget.
            f.restoring=None;
            f.landed=Some(Instant::now());
        }
        let more=f.step();
        if !more {
            if f.pending.is_some() && f.outgoing.is_some() && !f.arrived{
                // Allow the final geometry to reach the compositor first.
                f.arrived=true;
                if let Some((id,_))=f.pending {
                    if id.marked() && unsafe{IsIconic(id.0).as_bool()} {
                        if let Some((_,_,_,dest))=f.tracks.iter().find(|v|v.1==id){
                            f.handoff=unsafe{Handoff::begin(f.host,*dest)};
                        }
                    }
                }
                timer(self.host,MOTION,16);
                return;
            }
            if let Some(read)=f.handoff.take() {
                match read.pixels.try_recv(){
                    Ok(pixels) if read.start.elapsed().as_millis()<=64 && f.pending.is_some_and(|(id,_)|id.marked() && unsafe{IsIconic(id.0).as_bool()})=>{
                        f.still=unsafe{Still::present(f.host,pixels)};
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) if read.start.elapsed().as_millis()<40=>{
                        f.handoff=Some(read);
                        timer(self.host,MOTION,10);
                        return;
                    }
                    _=>{} // The live DWM thumbnail remains through the fade.
                }
            }
            if let Some((id,focus))=f.pending.take(){
                if id.valid() && self.groups.first().is_some_and(|g|g[0].id==id){
                    // Keep the last frame opaque through asynchronous restore.
                    f.restoring=Some(Instant::now());
                    self.apply(focus);
                    if self.open{self.paint();}
                    self.sync_sidebar();
                    timer(self.host,SETTLE,110);
                    timer(self.host,MOTION,12);
                    return;
                }
                self.flight=None;
                self.begin();
                return;
            }
            self.flight=None;
        }else{
            if f.outgoing.is_some() && f.pending.is_some() && f.displayed.get()>0.68 && self.open && !self.closing {
                self.paint();
            }
            timer(self.host,MOTION,12);
        }
    }
    fn return_slot(&self)->RECT{
        let k=if self.wide(){self.unit()}else{1.};
        let h=self.px(if self.wide(){112.*k}else{72.});
        let center=height(self.screen)/2-self.pitch()*(self.compact_count().max(1) as i32-1)/2;
        rect(inset(self.screen)+self.px(18.*k),center-h/2,self.px(if self.wide(){165.*k}else{111.}),h)
    }
    fn choose(&mut self,id:Id,join:bool,slot:usize){
        if !id.valid() || self.blocked || !unsafe{eligible(id.0)}{return;}
        // A modal dialog, close or external restore may have arrived during a drag.
        if self.groups.iter().flatten().any(|e|!e.id.valid()) {self.show();return;}
        if slot>=LIMIT || slot>=self.visible{return;}
        let from=self.slot(slot);
        let to=self.return_slot();
        let offset=|r:RECT|rect(r.left+self.area.left-self.screen.left,r.top+self.area.top-self.screen.top,width(r),height(r));
        let old=self.groups.first().map(|g|g[0].clone());
        let id=if !join && self.groups.first().is_some_and(|g|g[0].id==id && g.len()>1) {
            self.groups[0][1].id
        }else{id};
        let changed=!self.groups.first().is_some_and(|g|g.iter().any(|e|e.id==id));
        if !select(&mut self.groups,id,join){return;}
        self.follow=None;cancel(self.host,FOLLOW);
        let mut last=self.flight.take();
        cancel(self.host,MOTION);
        if changed {
            let out=if join{None}else{old.as_ref()};
            let incoming=&self.groups[0][0];
            self.flight=if last.as_mut().is_some_and(|f|f.redirect(self.screen,offset(from),to,out,incoming)){
                last.take()
            }else{
                Flight::start(self.screen,offset(from),to,out,incoming,last.as_ref())
            };
        }
        self.launch(true);
    }
    fn follow(&mut self){
        let Some(id)=self.follow.take() else{return};
        if self.peek.is_none() && self.engaged && self.groups.first().is_some_and(|g|g[0].id==id) && !id.marked(){return;}
        if self.blocked || !id.valid() || unsafe{GetForegroundWindow()}!=id.0{return;}
        if crate::desktop_slide::active() || crate::desktop_slide::recent(){
            self.follow=Some(id);timer(self.host,FOLLOW,450);return;
        }
        if self.pending().is_some(){
            self.flight=None;cancel(self.host,MOTION);
            if self.open{self.paint();}
        }
        self.scan();
        if self.groups.first().is_some_and(|g|g[0].id==id){
            self.apply(false);
            self.hot=None;self.sync_sidebar();
        }
    }
    #[cfg(test)]
    fn event(&mut self,msg:u32,wp:usize){self.event_at(msg,wp,None);}
    fn event_at(&mut self,msg:u32,wp:usize,point:Option<POINT>){
        if self.blocked{return;}
        let p=point.unwrap_or_else(cursor);
        match msg{
            WALLPAPER if wp==SERIAL.load(Ordering::Relaxed) && crate::is_desktop(unsafe{GetForegroundWindow()})
                && !crate::desktop_slide::active() && !crate::desktop_raised() && !crate::overview::awake()=>{
                self.scan();
                self.wallpaper(true);
            }
            WM_MOUSEMOVE=>{
                cancel(self.host,CLOSE);
                unsafe{
                    let mut track=TRACKMOUSEEVENT{cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:self.host,dwHoverTime:0};
                    let _=TrackMouseEvent(&mut track);
                }
                if !self.open {timer(self.host,EDGE,90);}
                else {
                    let hot=self.index(p);
                    if self.hot!=hot || self.closing {
                        if hot.is_some() && self.arc(){self.expanded=true;}
                        self.closing=false;self.hot=hot;self.animate();
                    }
                }
            }
            0x02a3=>{cancel(self.host,EDGE);if self.drag.is_none() && self.open{timer(self.host,CLOSE,95);}}
            WM_TIMER=>{
                cancel(self.host,wp);
                match wp {
                    START=>self.begin(),
                    SETTLE=>self.sync_sidebar(),
                    RETURN if self.peek.is_none() && self.engaged && !self.blocked && self.drag.is_none()=>{
                        if self.groups.first().is_some_and(|g|g.iter().all(|e|!e.id.valid())) &&
                           crate::is_desktop(unsafe{GetForegroundWindow()}) && !crate::desktop_slide::active() && !crate::desktop_slide::recent(){
                            self.scan();
                            if self.groups.first().is_some_and(|g|g[0].id.marked()){self.apply(true);}
                            if self.open{self.paint();}
                        }
                    }
                    EDGE if !self.open && !self.outside(p)=>self.show(),
                    CLOSE if self.open && self.drag.is_none() && self.outside(p)=>self.sync_sidebar(),
                    REVEAL=>self.animate(),
                    FOLLOW=>self.follow(),
                    MOTION=>self.motion_tick(),
                    _=>{}
                }
            }
            WM_LBUTTONDOWN=>{
                if !self.open {self.show();return;}
                if !self.wide() && p.y<self.area.top+self.px(9.) && self.page>0 {self.page-=1;self.paint();return;}
                if !self.wide() && p.y>=self.area.bottom-self.px(9.) && self.page+self.visible<self.available(){self.page+=1;self.paint();return;}
                if let Some(i)=self.index(p){
                    if self.wide(){self.scroll.goal=self.scroll.at;self.scroll.velocity=0.;}
                    let Some(id)=self.rows.ids[i] else{return;};
                    self.drag=Some((id,p));unsafe{SetCapture(self.host);}
                }
            }
            WM_LBUTTONUP=>{
                if let Some((id,start))=self.drag.take(){
                    unsafe{let _=ReleaseCapture();}
                    // A moving card may have left the press coordinates by release.
                    let Some(i)=self.rows.ids.iter().position(|v|*v==Some(id)) else{return;};
                    if p.x>=self.area.right && contains(self.screen,p) {
                        self.choose(id,true,i);
                    }else if self.index(p)==Some(i) || (start.x.abs_diff(p.x)<4 && start.y.abs_diff(p.y)<4){
                        self.choose(id,unsafe{GetAsyncKeyState(VK_SHIFT.0 as i32)}<0,i);
                    }
                    if !contains(self.area,p){timer(self.host,CLOSE,320);}
                }
            }
            WM_CAPTURECHANGED=>{self.drag=None;if self.open && !contains(self.area,p){timer(self.host,CLOSE,320);}}
            WM_RBUTTONUP if self.open && self.pending().is_none()=>{
                if let Some(i)=self.index(p) {
                    let Some(id)=self.rows.ids[i] else{return;};
                    if split(&mut self.groups,id){self.apply(true);self.paint();}
                }
            }
            WM_MOUSEWHEEL if self.open && self.drag.is_none()=>{
                if self.wide(){
                    let count=self.available();
                    if count==0{return;}
                    if !self.arc(){
                        let anchor=self.index_before_expand(p).min(count-1);
                        self.scroll=Scroll{at:anchor as f32,goal:anchor as f32,velocity:0.};
                    }
                    self.expanded=true;
                    self.scroll.wheel((wp>>16) as i16,count);
                    self.closing=false;
                    self.hot=None;
                    self.animate();
                    return;
                }
                let old=self.page;
                self.page=if (wp>>16) as i16>0 {old.saturating_sub(1)}else{(old+1).min(self.available().saturating_sub(self.visible))};
                if self.page!=old {self.paint();}
            }
            _=>{}
        }
    }
}
pub fn event(h:HWND,msg:u32,wp:usize,point:Option<POINT>){
    RAILS.with(|v|{
        let Ok(mut rails)=v.try_borrow_mut() else{return};
        if let Some(r)=rails.iter_mut().find(|r|r.host==h){r.event_at(msg,wp,point);}
    });
}
pub fn off(){
    if !enabled(){return;}
    track_geometry(false);
    TRACK_TAP.store(false,Ordering::Relaxed);SERIAL.fetch_add(1,Ordering::Relaxed);DOWN.take();
    crate::genie::stage_edge(HWND::default());
    drop(RAILS.take());
    recover();
}
pub fn startup() {
    if !enabled() {toggle();}
}
/// Non-sensitive support information only. Never record window names or handles.
fn stage_diagnostics(){
    #[cfg(test)] if !enabled(){return;}
    let (total,visible,displays)=RAILS.with(|v|{
        let rails=v.borrow();
        let shown=rails.iter().filter(|r|unsafe{IsWindowVisible(r.host).as_bool()}).count();
        let dimensions=rails.iter().map(|r|format!("{}x{}@{:.0}%",width(r.screen),height(r.screen),100.*r.scale)).collect::<Vec<_>>().join(", ");
        (rails.len(),shown,dimensions)
    });
    let mode=if ICONS_ONLY.get(){"icons"}else{"dwm-thumbnail"};
    let recovered=guard::recovered();
    let text=format!("screens={total} visible={visible} renderer={mode} recovered={recovered}\ndisplays={displays}\n");
    let _=std::fs::write(std::path::Path::new(&crate::config::dir()).join("stage-start.log"),text);
}
pub fn toggle(){
    if enabled(){off();return;}
    let rails=std::iter::once(display::Display::primary()).chain(display::secondary()).filter_map(Rail::new).collect();
    RAILS.set(rails);
    TRACK_TAP.store(enabled(),Ordering::Relaxed);
    track_geometry(SIDEBAR.get() && enabled());
    RAILS.with(|v|if let Some(r)=v.borrow().first(){crate::genie::stage_edge(r.host);});
    RAILS.with(|v|for r in v.borrow().iter(){timer(r.host,START,100);});
    stage_diagnostics();
}
// A work-area change (including our own taskbar reservation) is not a
// request to disable Stage. Rebuild only after a real topology or DPI change.
pub fn displays_settled(){
    if !enabled(){return;}
    let screens=std::iter::once(display::Display::primary()).chain(display::secondary()).collect::<Vec<_>>();
    let matches=RAILS.with(|v|{
        let rails=v.borrow();
        rails.len()==screens.len() && screens.iter().all(|d|rails.iter().any(|r|
            r.screen==d.rect && (r.scale-(d.scale as f32).clamp(0.8,2.5)).abs()<0.001))
    });
    if !matches{off();toggle();}
}
fn covers_monitor(window:RECT,screen:RECT)->bool{
    // DWM can report a border just outside the monitor or round at scaled DPI.
    (window.left-screen.left).abs()<=12 && (window.top-screen.top).abs()<=12 &&
    (window.right-screen.right).abs()<=12 && (window.bottom-screen.bottom).abs()<=12
}
pub fn fullscreen(screen:Option<RECT>){
    if !enabled(){return;}
    let fg=unsafe{GetForegroundWindow()};
    RAILS.with(|v|for r in v.borrow_mut().iter_mut(){
        let full=screen.is_some_and(|b|covers_monitor(b,r.screen));
        if full {
            if shell::window_pid(fg)!=std::process::id(){r.full_owner=Some(Id(fg,shell::window_pid(fg)));}
        }else if let Some(id)=r.full_owner{
            // A full-screen video may continue on one monitor while the user
            // works on the other. Forget it once it exits or loses that screen.
            let mut b=RECT::default();
            let replaced=unsafe{GetWindowRect(fg,&mut b).is_ok() &&
                contains(r.screen,POINT{x:b.left+width(b)/2,y:b.top+height(b)/2}) &&
                shell::window_pid(fg)!=std::process::id()};
            let mut cloaked=0u32;
            if replaced || !id.valid() || unsafe{
                !IsWindowVisible(id.0).as_bool() || IsIconic(id.0).as_bool() ||
                GetWindowLongPtrW(id.0,GWL_STYLE)&WS_CAPTION.0 as isize==WS_CAPTION.0 as isize ||
                GetWindowRect(id.0,&mut b).is_err() || !covers_monitor(b,r.screen) ||
                (DwmGetWindowAttribute(id.0,DWMWA_CLOAKED,&mut cloaked as *mut u32 as *mut _,4).is_ok() && cloaked!=0)
            }{r.full_owner=None;}
        }
        r.block(full || r.full_owner.is_some());
        // Reuse the regular desktop refresh if a resize lost WM_MOUSELEAVE.
        if SIDEBAR.get() && !r.blocked && r.drag.is_none() && r.engaged &&
            r.groups.iter().flatten().any(|e|!e.id.valid()){
            r.scan();
        }
        if !r.blocked && r.drag.is_none() && (r.open || SIDEBAR.get()) && (!r.open || r.outside(cursor())){
            r.sync_sidebar();
        }
    });
}
// A dock click should restore just the selected workspace, even when the
// dock icon owns several windows that were deliberately split apart.
pub fn activate_parked(h:HWND)->bool{
    if !parked(h){return false;}
    RAILS.with(|rails|{
        let mut rails=rails.borrow_mut();
        let id=Id(h,shell::window_pid(h));
        for rail in rails.iter_mut(){
            if rail.blocked || !rail.engaged || !id.marked(){continue;}
            if !rail.groups.iter().flatten().any(|e|e.id==id){continue;}
            rail.scan();
            if rail.pending()==Some(id){return true;}
            let previous=rail.groups.first().and_then(|g|g.first()).cloned();
            let side=rail.return_slot();
            let from=rail.thumbs.iter().position(|t|t.id==id).filter(|&i|rail.open && i<rail.visible)
                .map(|i|{let mut r=rail.slot(i);let dx=rail.area.left-rail.screen.left;r.left+=dx;r.right+=dx;let dy=rail.area.top-rail.screen.top;r.top+=dy;r.bottom+=dy;r})
                .unwrap_or(side);
            if !select(&mut rail.groups,id,false){return false;}
            let last=rail.flight.take();
            rail.flight=Flight::start(rail.screen,from,side,previous.as_ref(),&rail.groups[0][0],last.as_ref());
            rail.launch(true);
            return true;
        }
        false
    })
}
pub fn foreground(h:HWND){
    if !enabled(){return;}
    if crate::is_desktop(h){
        RAILS.with(|v|for r in v.borrow().iter(){if r.engaged {timer(r.host,RETURN,180);}});
        return;
    }
    let mut b=RECT::default();
    unsafe{
        if !eligible(h) || IsIconic(h).as_bool() || GetWindowRect(h,&mut b).is_err(){return;}
    }
    let p=POINT{x:b.left+width(b)/2,y:b.top+height(b)/2};
    RAILS.with(|v|for r in v.borrow_mut().iter_mut(){
        if !r.blocked && contains(r.screen,p) && r.drag.is_none()
            && !(r.engaged && r.groups.first().is_some_and(|g|g[0].id.0==h && g[0].id.valid() && !g[0].id.marked())){
            r.follow=Some(Id(h,shell::window_pid(h)));
            timer(r.host,FOLLOW,82);
        }
    });
}
pub fn moved(h:HWND){
    if !enabled(){return;}
    let p=cursor();
    RAILS.with(|v|for r in v.borrow_mut().iter_mut(){
        if !r.blocked && (r.open || SIDEBAR.get()){r.sync_sidebar();}
        if r.engaged && !r.blocked && r.pending().is_none() && contains(r.screen,p) && p.x>=r.area.left && p.x<r.area.left+r.px(24.)
            && split(&mut r.groups,Id(h,shell::window_pid(h))){
            r.apply(true);
            r.sync_sidebar();
        }
    });
}


#[cfg(test)]
mod tests{
    use super::*;
    fn fake(n:usize)->Entry{Entry{id:Id(HWND(n as *mut _),n as u32),bounds:rect(80,50,800,600),app:n.to_string(),layout:None,title:n.to_string()}}
    #[test]
    fn left_dock_inset_is_monitor_local(){
        let a=rect(-1920,0,1920,1080);
        set_dock_inset(Some((a,80)));
        assert_eq!(inset(a),80);
        assert_eq!(inset(rect(0,0,1920,1080)),0);
        set_dock_inset(None);
        assert_eq!(inset(a),0);
    }
    #[test]
    fn wallpaper_click_rejects_drag_and_hold(){
        let p=POINT{x:-200,y:34};
        assert!(click(p,p,100));
        assert!(!click(p,POINT{x:-210,..p},100));
        assert!(!click(p,p,620));
    }
    #[test]
    #[ignore]
    fn wallpaper_probe(){
        unsafe{
            use windows::Win32::System::Com::*;
            CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok().unwrap();
            for d in std::iter::once(display::Display::primary()).chain(display::secondary()){
                for i in 1..10{
                    for j in 1..10{
                        let p=POINT{x:d.rect.left+width(d.rect)*i/10,y:d.rect.top+height(d.rect)*j/10};
                        if blank(p){println!("wallpaper {},{} {}",p.x,p.y,crate::class_of(WindowFromPoint(p)));CoUninitialize();return;}
                    }
                }
            }
            CoUninitialize();
            panic!("No exposed wallpaper detected");
        }
    }
    #[test]
    fn fullscreen_matches_only_its_monitor(){
        let screen=rect(-1920,0,1920,1080);
        assert!(covers_monitor(screen,screen));
        assert!(covers_monitor(rect(-1928,-8,1936,1096),screen));
        assert!(!covers_monitor(rect(0,0,1920,1080),screen));
        assert!(!covers_monitor(rect(-1920,30,1920,990),screen));
    }
    #[test]
    fn auto_group_respects_split_and_profiles(){
        let mut gs=Vec::new();
        let list=||{let mut v=vec![fake(1),fake(2),fake(3)];v[1].app="1".into();v[2].app="1#profile:b".into();v};
        reconcile(&mut gs,list());
        assert_eq!((gs.len(),gs[0].len()),(2,2));
        assert!(split(&mut gs,fake(2).id));
        reconcile(&mut gs,list());
        assert_eq!(gs.len(),3);
        assert!(select(&mut gs,fake(3).id,true));
        reconcile(&mut gs,list());
        assert_eq!((gs.len(),gs[0].len()),(2,2));
    }
    #[test]
    fn split_merge_and_reused_handles(){
        let mut gs=Vec::new();
        reconcile(&mut gs,(1..6).map(fake).collect());
        assert!(select(&mut gs,fake(4).id,true));
        assert_eq!((gs.len(),gs[0].len()),(4,2));
        assert!(select(&mut gs,fake(2).id,false));
        assert!(split(&mut gs,fake(4).id));
        assert!(!split(&mut gs,fake(4).id));
        let mut reused=fake(4);reused.id.1=777;
        reconcile(&mut gs,vec![fake(2),reused]);
        assert_eq!(gs.len(),2);
        assert!(!select(&mut gs,fake(4).id,false));
    }
    #[test]
    fn arc_wheel_reverses_and_clamps(){
        let mut s=Scroll::default();
        s.wheel(-30,9);s.wheel(-90,9);
        assert_eq!(s.goal,1.);
        s.step(0.016,false);assert!(s.at>0. && s.at<1.);
        s.wheel(-2400,9);assert_eq!(s.goal,8.);
        for _ in 0..6{s.step(0.016,false);}
        s.wheel(2400,9);
        for _ in 0..100{s.step(0.016,false);}
        assert_eq!((s.at,s.velocity),(0.,0.));
        s.wheel(-120,0);assert_eq!(s.goal,0.);
    }
    #[test]
    fn perspective_covers_every_column_and_hover_settles(){
        let mut spring=Spring::default();
        for i in 0..100{
            spring.step(i<6 || i>=11,0.016,false);
            assert!((0.0..=1.0).contains(&spring.v));
        }
        assert_eq!(spring.v,1.);
        for w in [28,97,127,211] {
            let r=rect(-10,20,w,80);
            let (mut x,mut u)=(r.left,0);
            for i in 0..BANDS {
                let (src,dst)=band(r,(1920,1080),i,1.);
                assert_eq!((src.left,dst.left),(u,x));
                assert!(width(dst)>0 && height(dst)>0);
                (u,x)=(src.right,dst.right);
            }
            assert_eq!((u,x),(1920,r.right));
        }
    }
    #[test]
    fn sidebar_reorder_tracks_window_identity(){
        let mut m=RowMotion::default();
        let mut lift:[Spring;LIMIT]=Default::default();
        let ids=|a:[usize;4]|std::array::from_fn(|i|a.get(i).map(|&id|fake(id).id));
        let t=Instant::now();
        let at=|ms|t+std::time::Duration::from_millis(ms);
        m.update(ids([1,2,3,4]),t,true,&mut lift);
        lift[1].v=0.7;
        m.update(ids([5,1,2,4]),t,true,&mut lift);
        assert_eq!(m.offset[1],-1.);
        assert_eq!(m.offset[3],0.);
        assert_eq!(lift[2].v,0.7);
        m.update(ids([5,1,2,4]),at(135),true,&mut lift);
        assert!(m.offset[1]>-1. && m.offset[1]<0.);
        let y=1.+m.offset[1];
        m.update(ids([3,5,1,2]),at(135),true,&mut lift);
        assert!((2.+m.offset[2]-y).abs()<0.001);
        m.update(ids([3,5,1,2]),at(510),true,&mut lift);
        assert!(m.start.is_none() && m.offset[2]==0.);
        m.update(ids([1,2,3,4]),at(520),false,&mut lift);
        assert!(m.start.is_none() && m.opacity[0]==1.);
    }
    #[test]
    fn motion_uses_monitor_coordinates(){
        let screen=rect(-1920,-360,1920,1080);
        let r=local(rect(-1820,-310,1300,900),screen);
        let t=rect(10,300,150,80);
        assert_eq!(r,rect(100,50,1300,900));
        assert_eq!(tween(r,t,0.),r);
        assert_eq!(tween(r,t,1.),t);
        for i in 0..100{let a=tween(t,r,i as f32/100.);assert!((150..=1300).contains(&width(a)));}
        assert!(!enabled());
    }
    #[link(name="psapi")]
    unsafe extern "system"{fn GetProcessMemoryInfo(h:isize,b:*mut usize,n:u32)->i32;}
    #[link(name="user32")]
    unsafe extern "system"{fn GetGuiResources(h:isize,kind:u32)->u32;}
    fn sample(s:&str)->(u32,u32){
        let mut m=[0usize;10];
        unsafe{
            assert_ne!(GetProcessMemoryInfo(-1,m.as_mut_ptr(),80),0);
            let res=(GetGuiResources(-1,0),GetGuiResources(-1,1));
            println!("{s} WS={:.2} peak={:.2} private={:.2} GDI/USER={res:?}",m[2] as f64/1048576.,m[1] as f64/1048576.,m[9] as f64/1048576.);
            res
        }
    }

    /// Exercise edge-enter, reveal and teardown without ever switching the
    /// input desktop. No mouse movement, input injection or screen capture.
    #[test]
    #[ignore="private Win32 desktop with temporary test windows"]
    fn stage_edge_regression(){
        let _desktop=test_desktop::Desktop::isolated();
        let display=display::Display::primary();
        let pid=std::process::id();
        let mut list=Vec::new();
        unsafe{
            for i in 0..8{
                let bounds=rect(320+12*i,100+8*i,640,410);
                let h=CreateWindowExW(WINDOW_EX_STYLE::default(),w!("STATIC"),w!("Stage test"),WS_OVERLAPPEDWINDOW,
                    bounds.left,bounds.top,width(bounds),height(bounds),None,None,GetModuleHandleW(None).unwrap(),None).unwrap();
                if i%2==0{
                    let icon=LoadIconW(None,IDI_INFORMATION).unwrap();
                    SendMessageW(h,WM_SETICON,WPARAM(ICON_BIG as usize),LPARAM(icon.0 as isize));
                }
                let _=ShowWindow(h,SW_SHOWNOACTIVATE);
                list.push(Entry{id:Id(h,pid),bounds,app:i.to_string(),layout:None,title:format!("窗口 🪟 {i} {}", "文档 ".repeat(90))});
            }
        }
        let _=crate::gfx::ui_face();
        let mut real=Rail::new(display).unwrap();
        let edge=POINT{x:real.area.left+1,y:(real.area.top+real.area.bottom)/2};
        for _ in 0..12{
            real.event_at(WM_MOUSEMOVE,0,Some(edge));
            real.event_at(WM_TIMER,EDGE,Some(edge));
            assert!(real.open,"real edge timer did not open the rail");
            real.event_at(0x02a3,0,Some(edge));
            real.event_at(WM_TIMER,CLOSE,Some(POINT{x:real.screen.right-2,..edge}));
            real.collapse();
        }
        drop(real);
        let mut frames=0;
        let mut opens=0;
        let mut live=0;
        let mut initial=None;
        let cycles=std::env::var("MACDOCK_STAGE_CYCLES").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(2).clamp(1,64);
        for iteration in 0..cycles{
            for (left,top,w,h,scale) in [(0,0,2560,1440,1.),(0,0,2560,1440,1.25),(0,0,2560,1600,1.5),
                  (-1920,-90,1920,1080,1.75),(0,0,3840,2160,2.),(1920,0,1080,1920,2.5),(0,0,1280,720,3.)]{
                let d=display::Display{rect:rect(left,top,w,h),scale,..display};
                let mut r=Rail::new(d).unwrap();
                for count in [0,1,4,8]{
                    ICONS_ONLY.set(iteration%2==1);
                    r.groups=list.iter().take(count).cloned().map(|e|vec![e]).collect();
                    if count>0 && iteration%4>=2{r.groups[0][0].id.1=0;}
                    r.unfold();opens+=1;
                    r.reveal.v=1.;
                    r.paint();frames+=2;
                    assert_eq!(r.thumbs.len(),r.visible);
                    assert!(r.visible<=LIMIT && r.open);
                    if !ICONS_ONLY.get(){live+=r.thumbs.iter().filter(|t|!t.parts.is_empty()).count();}
                    else {assert!(r.thumbs.iter().all(|t|t.parts.is_empty()));}
                    if count>0{
                        let s=r.slot(0);
                        let p=POINT{x:r.area.left+(s.left+s.right)/2,y:r.area.top+(s.top+s.bottom)/2};
                        assert_eq!(r.index(p),Some(0));
                        r.event_at(WM_MOUSEMOVE,0,Some(p));
                        r.event_at(WM_MOUSEWHEEL,(-120i16 as u16 as usize)<<16,Some(p));
                        r.scroll.at=r.scroll.goal;r.spread.v=if r.wide(){1.}else{0.};
                        r.paint();frames+=3;
                        // A disappearing source, a failed registration in the
                        // middle and an order change while the rail is moving.
                        r.groups.reverse();
                        r.groups[0][0].id.1=pid.wrapping_add(1);
                        r.groups.insert(1,Vec::new());
                        r.paint();frames+=1;
                        for (i,t) in r.thumbs.iter().enumerate(){
                            assert_eq!(t.id,r.groups[r.first+r.page+i][0].id);
                            if t.id.1!=pid{assert!(t.parts.is_empty());}
                        }
                        r.groups.clear();
                        r.paint();frames+=1;
                        assert!(r.thumbs.is_empty() && r.visible==0);
                    }
                    r.collapse();
                    assert!(!r.open && r.overlay.is_none() && r.scratch.is_none() && r.icons.is_empty());
                }
            }
            if iteration==0{initial=Some(sample("warm"));}
        }
        ICONS_ONLY.set(false);
        let before=initial.unwrap();
        let after=sample("after repeated edge reveals");
        assert!(after.0<=before.0+2 && after.1<=before.1+2,"resource growth {before:?} -> {after:?}");
        // Invalidate an actual HWND after registration, not just its cached PID.
        let mut rail=Rail::new(display).unwrap();
        rail.groups=vec![vec![list.pop().unwrap()]];
        rail.unfold();
        unsafe{DestroyWindow(rail.groups[0][0].id.0).unwrap();}
        rail.paint();assert!(rail.thumbs[0].parts.is_empty());
        rail.block(true);assert!(!rail.open);
        drop(rail);
        for e in list{unsafe{DestroyWindow(e.id.0).unwrap();}}
        println!("12 edge timer cycles, additional opens={opens}, paint passes={frames}, live thumbnails={live}");
    }

    #[test]
    #[ignore="isolated stage windows on a Windows desktop"]
    fn stage_live(){
        unsafe{
            let _=windows::Win32::System::Com::CoInitializeEx(None,windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            let mut list=vec![];
            let d=display::Display::primary();
            for i in 0..7{
                // A running second Dock may draw an unrelated genie over the sampling
                // point. Also allow a non-overlapping arrangement for that environment.
                let bounds=if std::env::var_os("STAGE_SEPARATE").is_some() && i!=1 {
                    rect(d.rect.left+10*i,d.rect.top+110+15*i,390,420)
                }else{rect(d.rect.left+600+10*i,d.rect.top+110+15*i,790,570)};
                let h=CreateWindowExW(WINDOW_EX_STYLE(0),w!("STATIC"),w!("Stage test"),WS_OVERLAPPEDWINDOW,
                    bounds.left,bounds.top,width(bounds),height(bounds),None,None,GetModuleHandleW(None).unwrap(),None).unwrap();
                if let Ok(icon)=LoadIconW(None,[IDI_INFORMATION,IDI_WARNING,IDI_APPLICATION,IDI_QUESTION,IDI_INFORMATION][i as usize%5]){
                    SendMessageW(h,WM_SETICON,WPARAM(ICON_BIG as usize),LPARAM(icon.0 as isize));
                }
                let _=ShowWindow(h,SW_SHOWNOACTIVATE);
                list.push(Entry{id:Id(h,shell::window_pid(h)),bounds,app:i.to_string(),layout:None,title:format!("Stage test {}",i+1)});
            }
            let mut msg=MSG::default();
            let mut pump=|ms:u128|{
                let start=Instant::now();
                while start.elapsed().as_millis()<ms{
                    while PeekMessageW(&mut msg,None,0,0,PM_REMOVE).as_bool(){DispatchMessageW(&msg);}
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            };
            pump(60);
            let clients=list.clone();
            let before=sample("baseline");
            let mut r=Rail::new(d).unwrap();
            let second=display::secondary().into_iter().filter_map(Rail::new).collect::<Vec<_>>();
            sample("collapsed");
            if std::env::var_os("STAGE_IDLE").is_some(){
                let cpu=|| {
                    use windows::Win32::System::Threading::{GetProcessTimes,GetCurrentProcess};
                    let mut a=Default::default();
                    let mut b=Default::default();
                    let mut k=Default::default();
                    let mut u=Default::default();
                    GetProcessTimes(GetCurrentProcess(),&mut a,&mut b,&mut k,&mut u).unwrap();
                    [k,u].iter().map(|t|((t.dwHighDateTime as u64)<<32)+t.dwLowDateTime as u64).sum::<u64>()
                };
                let mut m=MSG::default();
                let mut n=0;
                let start=Instant::now();
                let before=cpu();
                SetTimer(r.host,900,10000,None);
                while GetMessageW(&mut m,None,0,0).as_bool(){
                    if m.hwnd==r.host && m.message==WM_TIMER && m.wParam.0==900{break;}
                    n+=1;DispatchMessageW(&m);
                }
                cancel(r.host,900);
                println!("idle {:.3}s CPU {:.3}ms messages {}",start.elapsed().as_secs_f32(),(cpu()-before) as f64/10000.,n);
            }
            reconcile(&mut r.groups,list);
            r.apply(false);pump(80);
            assert_eq!(r.available(),clients.len()-1);
            if std::env::var_os("STAGE_FRAME_CHECK").is_some(){
                crate::flyout::set_motion(true);
                let next=r.groups[1][0].clone();
                let b=next.bounds;
                r.open=true;r.reveal.v=1.;r.paint();
                pump(100);
                r.choose(next.id,false,0);
                let start=Instant::now();
                let mut forced=0;
                let mut darkest=255;
                while start.elapsed().as_millis()<700{
                    pump(3);
                    if r.flight.is_some(){r.motion_tick();}
                    if !IsIconic(next.id.0).as_bool() && std::env::var_os("STAGE_TEST_CLEAR").is_some(){
                        use windows::Win32::Graphics::Gdi::*;
                        let dc=GetDC(next.id.0);
                        let clear=r.flight.as_ref().is_some_and(|f|f.restoring.is_some() || f.landed.is_some_and(|t|t.elapsed().as_millis()<35));
                        if clear{forced+=1;}
                        PatBlt(dc,140,70,150,140,if clear{BLACKNESS}else{WHITENESS}).unwrap();
                        ReleaseDC(next.id.0,dc);
                    }
                    let _=DwmFlush();
                    if start.elapsed().as_millis()<190{continue;}
                    let image=gfx::capture_screen(b.left+180,b.top+130,32,32).unwrap();
                    let avg=image.data().chunks_exact(4).map(|p|p[0] as u32).sum::<u32>()/1024;
                    if !IsIconic(next.id.0).as_bool(){
                        if std::env::var_os("STAGE_TRACE").is_some(){
                            let mut layers=vec![];
                            let mut win=GetTopWindow(None);
                            while let Ok(h)=win{
                                let mut bounds=RECT::default();
                                if IsWindowVisible(h).as_bool() && GetWindowRect(h,&mut bounds).is_ok() && contains(bounds,POINT{x:b.left+180,y:b.top+130}){
                                    layers.push(if h==next.id.0{"target".to_string()}else{crate::class_of(h)});
                                    if h==next.id.0||layers.len()>5{break;}
                                }
                                win=GetWindow(h,GW_HWNDNEXT);
                            }
                            println!("frame={} bright={} forced={} still={} layers={layers:?}",start.elapsed().as_millis(),avg,forced,r.flight.as_ref().is_some_and(|f|f.still.is_some()));
                        }
                        darkest=darkest.min(avg);
                    }
                }
                if std::env::var_os("STAGE_TEST_CLEAR").is_some(){
                    println!("forced blank frames={forced}, minimum displayed luminance={darkest}");
                    assert!(forced>0 && darkest>240);
                }
                drop(r);
                for e in &clients{let _=DestroyWindow(e.id.0);}
                return;
            }
            assert!(select(&mut r.groups,clients[1].id,true));
            r.apply(false);pump(80);
            r.wallpaper(false);pump(80);
            assert_eq!(r.available(),r.groups.len());
            assert!(clients.iter().all(|e|e.id.marked()));
            r.wallpaper(false);pump(80);
            assert!(clients[..2].iter().all(|e|e.id.marked() && IsIconic(e.id.0).as_bool()));
            pump(260);r.motion_tick();pump(80);r.motion_tick();pump(115);r.motion_tick();
            assert!(clients[..2].iter().all(|e|!e.id.marked() && !IsIconic(e.id.0).as_bool()));
            assert!(split(&mut r.groups,clients[1].id));
            r.apply(false);pump(80);
            assert!(r.groups[1][0].id.marked());
            assert!(r.groups[1][0].layout.is_some());
            // Test native placement drift without moving any user window.
            let parked=&r.groups[1][0];
            let mut altered=parked.layout.unwrap();
            altered.rcNormalPosition.left+=47;
            altered.rcNormalPosition.right+=47;
            altered.showCmd=SW_SHOWMINNOACTIVE.0 as u32;
            SetWindowPlacement(parked.id.0,&altered).unwrap();
            parked.restore();pump(80);
            let mut actual=RECT::default();
            GetWindowRect(parked.id.0,&mut actual).unwrap();
            assert_eq!(actual,parked.bounds);
            assert!(!IsIconic(parked.id.0).as_bool());
            println!("placement drift repaired");
            r.apply(false);pump(50);
            r.open=true;r.reveal.v=1.;r.reset_scroll();
            r.paint();
            println!("live DWM={}",r.thumbs.iter().filter(|t|!t.parts.is_empty()).count());
            assert_eq!(r.thumbs.len(),r.visible);
            if r.wide(){assert!(r.thumbs.iter().all(|t|t.parts.len()==1));}
            assert!(!r.thumbs.iter().any(|t|t.id==r.groups[0][0].id));
            assert_eq!(r.thumbs[0].id,r.groups[1][0].id);
            println!("active excluded, compact {}x{}",width(r.area),height(r.area));
            sample("visible");
            r.sync_sidebar();
            for _ in 0..42 {
                if !r.open{break;}
                r.tick=Instant::now()-std::time::Duration::from_millis(16);
                r.animate();
                pump(1);
            }
            assert!(!r.open && r.thumbs.is_empty() && r.overlay.is_none());
            r.block(true);
            assert!(!IsWindowVisible(r.host).as_bool());
            r.block(false);cancel(r.host,START);
            assert!(!r.open && width(r.area)<=10);
            println!("auto-hide, full-screen suppression, edge restore OK");
            SIDEBAR.set(true);
            let active=r.groups[0][0].id.0;
            let original=r.groups[0][0].bounds;
            // Exercise only the temporary fixture, never reposition a user window.
            SetWindowPos(active,HWND::default(),d.rect.left+10,d.rect.top+height(d.rect)/3,0,0,SWP_NOSIZE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap();
            assert!(!r.room());
            SetWindowPos(active,HWND::default(),original.left,original.top,0,0,SWP_NOSIZE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap();
            SIDEBAR.set(false);
            r.open=true;r.reveal.v=1.;r.paint();
            if std::env::var_os("ARC_QUICK").is_some(){
                r.expanded=true;r.spread.v=1.;
                r.scroll.at=2.;r.scroll.goal=2.;r.paint();
                let _=DwmFlush();pump(250);
                let pm=gfx::capture_screen(r.area.left,r.area.top,width(r.area) as u32,height(r.area) as u32).unwrap();
                gfx::save_png("target/arc.png",pm.width(),pm.height(),pm.data());
                drop(r);for e in &clients{let _=DestroyWindow(e.id.0);}return;
            }
            if r.wide(){
                assert!(!r.expanded);r.hot=Some(0);
                let fg=GetForegroundWindow();
                for delta in [-120i16,-120,-120,-120,-120,120,120,120,120,120]{
                    r.event(WM_MOUSEWHEEL,(delta as u16 as usize)<<16);
                    assert!(r.expanded);r.spread.step(true,0.016,true);r.scroll.step(0.016,true);r.paint();
                    let i=r.scroll.at as usize-r.page;
                    let dest=r.slot(i);
                    assert_eq!(r.index(POINT{x:r.area.left+dest.left+16,y:r.area.top+height(r.area)/2}),Some(i));
                    assert_eq!(r.thumbs[i].id,r.groups[r.base()+r.scroll.at as usize][0].id);
                    pump(1);
                }
                println!("wheel round trip, focus unchanged={}",fg==GetForegroundWindow());
                crate::flyout::set_motion(true);
                r.scroll.at=(r.available()-1) as f32;
                r.paint();
                r.fold();
                assert!(r.arc());
                for frame in 0..40 {
                    let prev=r.spread.v;
                    r.tick=Instant::now()-std::time::Duration::from_millis(16);
                    r.animate();
                    // A reversal preserves velocity and may coast briefly.
                    assert!((prev-r.spread.v).abs()<0.25, "frame={frame}, {prev} -> {}", r.spread.v);
                    if frame<=4 {assert!(r.spread.v<=prev);}
                    if frame==4 {
                        assert!(r.arc());
                        r.event(WM_MOUSEWHEEL,(120usize)<<16);
                        assert!(r.expanded && r.spread.v>0.);
                        r.fold();
                    }
                }
                assert!(!r.arc() && r.page==0 && width(r.area)==r.compact_width());
                println!("deep return and interrupted fold OK");
            }
            let handles=r.thumbs.iter().map(|t|t.parts[0].0).collect::<Vec<_>>();
            for i in 0..12 {r.hot=Some(i%r.visible);r.paint();}
            assert!(handles.iter().copied().eq(r.thumbs.iter().map(|t|t.parts[0].0)));
            let _=DwmFlush();pump(90);
            crate::flyout::set_motion(true);
            let t=Instant::now();
            for n in 0..40 {
                r.hot=if n<12 {Some(2)}else if n<24 {Some(0)}else{None};
                r.tick=Instant::now()-std::time::Duration::from_millis(16);
                r.animate();
                // Keep the synthetic windows responsive even on an unoptimized build.
                if n%8==7 {pump(1);}
            }
            println!("40 hover frames in {:?}",t.elapsed());
            r.hot=None;
            for _ in 0..25 {
                pump(1);
                r.tick=Instant::now()-std::time::Duration::from_millis(16);
                r.animate();
            }
            pump(1);
            assert!(r.scratch.is_none());
            if r.wide() && r.visible>=3 {
                let stayed=r.groups[1][0].id;
                let first=r.slot(0).top;
                r.groups[1..=3].rotate_right(1);
                r.paint();
                assert_eq!(r.slot(1).top,first);
                r.rows.start=Some(Instant::now()-std::time::Duration::from_millis(120));
                r.paint();
                let mid=r.slot(1);
                let p=POINT{x:r.area.left+mid.left+18,y:r.area.top+(mid.top+mid.bottom)/2};
                assert_eq!(r.index(p),Some(1));
                assert_eq!(r.rows.ids[1],Some(stayed));
                r.rows.start=Some(Instant::now()-std::time::Duration::from_millis(400));
                r.animate();
                assert!(first<mid.top && mid.top<r.slot(1).top && r.rows.start.is_none());
                println!("live sidebar reflow + moving hit test OK: {first} -> {} -> {}",mid.top,r.slot(1).top);
            }
            let now=Instant::now();
            for i in 0..80 {
                let e=r.groups[1][0].clone();
                assert!(select(&mut r.groups,e.id,false));
                r.apply(false);
                r.hot=Some(i%4);for j in 0..4{r.lift[j].v=if j==i%4{1.}else{0.};}
                r.paint();
                pump(10);
                assert!(!IsIconic(e.id.0).as_bool());
                assert!(r.groups[1][0].id.marked());
                assert!(IsIconic(r.groups[1][0].id.0).as_bool());
                if i==9 || i==79 {sample(&format!("switch {}",i+1));}
            }
            assert!(!r.thumbs.iter().any(|t|t.id==r.groups[0][0].id));
            println!("80 switches in {:?}",now.elapsed());
            if std::env::var_os("STAGE_PREVIEW").is_some(){
                r.scroll.at=2.;r.scroll.goal=2.;
                let extra=r.groups.last().unwrap()[0].clone();r.groups[1].push(extra);
                r.paint();
                let _=DwmFlush();pump(90);
                if let Some(pm)=gfx::capture_screen(r.area.left,r.area.top,width(r.area) as u32,height(r.area) as u32){
                    gfx::save_png("target/stage-probe.png",pm.width(),pm.height(),pm.data());
                    r.groups[1].pop();
                }
            }
            let a=r.slot(0);
            let b=r.slot(1);
            crate::flyout::set_motion(true);
            let f=Flight::start(d.rect,a,b,Some(&clients[0]),&clients[1],None).unwrap();
            while f.step(){pump(15);}
            drop(f);
            sample("after animation");
            for turn in 0..3 {
                let old=r.groups[0][0].clone();
                let next=r.groups[1][0].clone();
                assert!(select(&mut r.groups,next.id,false));
                let previous=r.flight.take();
                r.flight=Flight::start(d.rect,a,b,Some(&old),&next,previous.as_ref());
                if let Some(prev)=previous{
                    let cur=r.flight.as_ref().unwrap();
                    for (_,id,from,_) in &cur.tracks{
                        if let Some((_,_,start,end))=prev.tracks.iter().find(|v|v.1==*id){
                            assert_eq!(*from,tween(*start,*end,prev.displayed.get()));
                        }
                    }
                }
                r.launch(false);
                if turn==0{assert!(!old.id.marked() && !IsIconic(old.id.0).as_bool());}
                pump(35);
                r.motion_tick();
                pump(30);
                assert!(old.id.marked());
                assert_eq!(r.pending(),Some(next.id));
                assert!(IsIconic(next.id.0).as_bool());
                if turn==0 {continue;}
                r.motion_tick();
                pump(350);
                r.motion_tick();
                // Simulate a late UI tick after an asynchronous restore.
                pump(20);
                r.motion_tick();
                pump(110);
                r.motion_tick();
                assert!(r.flight.as_ref().is_some_and(|f|f.landed.is_some() && f.step()));
                pump(155);
                r.motion_tick();
                assert!(r.flight.is_none() && !next.id.marked() && !IsIconic(next.id.0).as_bool());
                assert!(old.id.marked());
            }
            println!("first-frame overlap, slow handoff, full fade and reversal OK");
            r.collapse();
            assert!(r.thumbs.is_empty());
            for e in &clients{e.id.release();}
            pump(100);
            for e in &clients{
                assert!(!e.id.marked());
                assert!(!IsIconic(e.id.0).as_bool());
                let mut b=RECT::default();
                GetWindowRect(e.id.0,&mut b).unwrap();
                assert_eq!(b,e.bounds);
            }
            let e=r.groups[0][0].clone();
            drop(r);drop(second);
            pump(80);
            let after=sample("disabled");
            assert!(after.0<=before.0+12 && after.1<=before.1+6);
            let hwnd=e.id.0;
            let _=ShowWindow(hwnd,SW_MAXIMIZE);
            pump(60);
            assert!(IsZoomed(hwnd).as_bool());
            e.id.park();
            // The async window operation may span more than one compositor frame.
            for _ in 0..30 {pump(10);if IsIconic(hwnd).as_bool(){break;}}
            assert!(IsIconic(hwnd).as_bool());
            e.id.release();
            pump(60);
            let restored=IsZoomed(hwnd).as_bool();
            let _=ShowWindow(hwnd,SW_RESTORE);
            assert!(restored,"lost maximized state");
            pump(80);
            let mut maximized=e.clone();
            let _=ShowWindow(hwnd,SW_MAXIMIZE);pump(60);
            maximized.remember();maximized.id.park();pump(100);
            maximized.restore();pump(100);
            assert!(IsZoomed(hwnd).as_bool());
            let _=ShowWindow(hwnd,SW_RESTORE);pump(60);
            let warm=sample("maximize only");
            for _ in 0..25 {
                let mut rail=Rail::new(d).unwrap();
                rail.groups=vec![vec![e.clone()]];
                rail.open=true;
                rail.paint();
                rail.collapse();
            }
            pump(80);
            let end=sample("25 reopen cycles");
            assert!(end.0<=warm.0+1 && end.1<=warm.1+1);
            for e in &clients {let _=DestroyWindow(e.id.0);}
        }
    }
}
