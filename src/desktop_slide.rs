//! Show Desktop: let Explorer own the actual minimize/restore set. Only
//! compositor thumbnails move. Idle desktop state holds geometry, never pixels.
use crate::{display, shell};
use std::{cell::RefCell,time::Instant};
use windows::core::w;
use windows::Win32::{Foundation::{HWND,RECT,POINT},Graphics::Dwm::*,
    System::LibraryLoader::GetModuleHandleW,UI::WindowsAndMessaging::*};

#[derive(Clone,Copy)]
struct Route { hwnd:HWND, pid:u32, bounds:RECT, screen:RECT, dx:i32, dy:i32 }
struct Image { id:isize, route:Route }
impl Drop for Image {
    fn drop(&mut self){unsafe{let _=DwmUnregisterThumbnail(self.id);}}
}
// A live DWM thumbnail can lose its backing pixels on the very first
// restore frame. Copy the settled composition once to a non-activating
// click-through layer. Blit straight into its redirection surface, no staging DIB.
struct Hold(HWND);
impl Drop for Hold {
    fn drop(&mut self){unsafe{let _=DestroyWindow(self.0);}}
}
impl Hold {
    fn take(r:RECT)->Option<Self>{
        use windows::Win32::{Graphics::Gdi::*,Foundation::COLORREF};
        let (w,h)=(width(r),height(r));
        if w<=0 || h<=0 || w as i64*h as i64>10_000_000 {return None;}
        unsafe{
            let layer=Self(CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TRANSPARENT|WS_EX_TOPMOST|WS_EX_LAYERED,
                w!("STATIC"),w!("Dock transition"),WS_POPUP,r.left,r.top,w,h,HWND::default(),HMENU::default(),
                GetModuleHandleW(None).ok()?,None).ok()?);
            SetLayeredWindowAttributes(layer.0,COLORREF(0),0,LWA_ALPHA).ok()?;
            let _=ShowWindow(layer.0,SW_SHOWNOACTIVATE);
            let _=UpdateWindow(layer.0);
            let screen=GetDC(HWND::default());
            if screen.is_invalid(){return None;}
            let target=GetDC(layer.0);
            let ok=!target.is_invalid() && BitBlt(target,0,0,w,h,screen,r.left,r.top,SRCCOPY|CAPTUREBLT).is_ok()
                && GdiFlush().as_bool();
            if !target.is_invalid(){ReleaseDC(layer.0,target);}
            ReleaseDC(HWND::default(),screen);
            if !ok{return None;}
            SetLayeredWindowAttributes(layer.0,COLORREF(0),255,LWA_ALPHA).ok()?;
            Some(layer)
        }
    }
    fn fade(&self,alpha:u8){
        unsafe{let _=SetLayeredWindowAttributes(self.0,windows::Win32::Foundation::COLORREF(0),alpha,LWA_ALPHA);}
    }
}
struct Plane { hwnd:HWND, images:Vec<Image>, hold:Option<Hold> }
impl Drop for Plane {
    fn drop(&mut self){ self.images.clear(); unsafe{let _=DestroyWindow(self.hwnd);} }
}
struct Flight {
    planes:Vec<Plane>, pos:f32, outward:bool, last:Instant, began:Instant,
    handoff:Option<Instant>, outgoing_start:bool, landed:bool, again:bool,
    input:Option<u32>,
}
thread_local! {
    static FRONT:std::cell::Cell<Option<Client>>=const{std::cell::Cell::new(None)};
    static FLIGHT:RefCell<Option<Flight>>=const{RefCell::new(None)};
    static RETURN:RefCell<Vec<Route>>=const{RefCell::new(Vec::new())};
    static LAST_SWITCH:std::cell::Cell<Option<Instant>>=const{std::cell::Cell::new(None)};
}
// Explorer restores a group in Z order and may activate a different member.
// Keep identity, never title or pixels. Only an unmodified Dock round trip
// may correct the selection, once, before the existing fade finishes.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Client { hwnd:HWND, pid:u32, thread:u32 }
impl Client {
    fn read(hwnd:HWND)->Option<Self>{
        if hwnd.0.is_null(){return None;}
        let mut pid=0;
        let thread=unsafe{GetWindowThreadProcessId(hwnd,Some(&mut pid))};
        (thread!=0 && pid!=0 && pid!=std::process::id()).then_some(Self{hwnd,pid,thread})
    }
    fn present(self,routes:&[Route])->bool {
        routes.iter().any(|r|r.hwnd==self.hwnd && r.pid==self.pid)
    }
}
fn input_stamp()->Option<u32>{
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo,LASTINPUTINFO};
    let mut info=LASTINPUTINFO{cbSize:std::mem::size_of::<LASTINPUTINFO>() as u32,..Default::default()};
    unsafe{GetLastInputInfo(&mut info).as_bool().then_some(info.dwTime)}
}

fn may_correct(original:Client, live:Option<Client>, current:Client, members:&[Route],
               before:Option<u32>, after:Option<u32>)->bool{
    before.is_some() && before==after && live==Some(original) && current!=original
        && original.present(members) && current.present(members)
}
fn restore_selection(before:Option<u32>){
    let Some(original)=FRONT.take() else{return};
    unsafe{
        let Some(current)=Client::read(GetForegroundWindow()) else{return};
        if !RETURN.with(|r|may_correct(original,Client::read(original.hwnd),current,&r.borrow(),before,input_stamp())){return;}
        let h=original.hwnd;
        if IsIconic(h).as_bool() || !IsWindowVisible(h).as_bool() || !windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(h).as_bool()
            || IsHungAppWindow(h).as_bool(){return;}
        let mut hidden=0u32;
        if DwmGetWindowAttribute(h,DWMWA_CLOAKED,&mut hidden as *mut _ as *mut _,4).is_err() || hidden!=0 {return;}
        // No synthetic Alt keystroke, forced topmost or cross-thread input attachment.
        if GetForegroundWindow()==current.hwnd && input_stamp()==before {let _=SetForegroundWindow(h);}
    }
}

#[test]
fn focus_correction_only_for_untouched_original_group(){
    let client=|i:u32|Client{hwnd:HWND(i as usize as *mut _),pid:i,thread:i};
    let a=client(1);let b=client(2);
    let members=[a,b].map(|c|Route{hwnd:c.hwnd,pid:c.pid,bounds:RECT::default(),screen:RECT::default(),dx:0,dy:0});
    let ok=|live,current,stamp|may_correct(a,live,current,&members,Some(17),stamp);
    assert!(ok(Some(a),b,Some(17)));
    assert!(!ok(Some(a),b,Some(18)));
    assert!(!ok(Some(a),client(3),Some(17)));
    assert!(!ok(None,b,Some(17)));
    assert!(!ok(Some(Client{thread:5,..a}),b,Some(17)));
    assert!(!ok(Some(a),a,Some(17)));
    assert!(!ok(Some(a),b,None));
}

fn width(r:RECT)->i32 {r.right-r.left}
fn height(r:RECT)->i32 {r.bottom-r.top}

// Off-centre windows follow the ray through their centre. Fan out the
// near-concentric ones so stacked maximized windows do not travel as a block.
fn vector(r:RECT,s:RECT,index:usize)->(i32,i32){
    let x=(r.left+r.right-s.left-s.right) as f32/width(s) as f32;
    let y=(r.top+r.bottom-s.top-s.bottom) as f32/height(s) as f32;
    let (u,v)=if x.abs().max(y.abs())<0.18 {
        [(1.,-0.16),(-1.,0.21),(-0.24,-1.),(0.28,1.)][index%4]
    }else{(x,y)};
    let reach=|d:f32,lo:i32,hi:i32|if d.abs()<0.0001 {f32::INFINITY}
        else{(if d<0. {lo}else{hi}) as f32/d.abs()};
    let t=reach(u,r.right-s.left+3,s.right-r.left+3)
        .min(reach(v,r.bottom-s.top+3,s.bottom-r.top+3));
    ((u*t).round() as i32,(v*t).round() as i32)
}
fn place(route:Route,p:f32)->RECT{
    let r=route.bounds;
    let k=p*p*(3.-2.*p);
    let x=(route.dx as f32*k).round() as i32-route.screen.left;
    let y=(route.dy as f32*k).round() as i32-route.screen.top;
    RECT{left:r.left+x,top:r.top+y,right:r.right+x,bottom:r.bottom+y}
}
fn routes()->Vec<Route>{
    let mut result:Vec<Route>=Vec::new();
    for app in shell::Shell::overview_windows(false) {
        let h=app.hwnd;
        let mut r=RECT::default();
        unsafe {
            if IsIconic(h).as_bool() || GetWindowRect(h,&mut r).is_err(){continue;}
        }
        if width(r)<24 || height(r)<24 {continue;}
        let s=display::at_point(POINT{x:(r.left+r.right)/2,y:(r.top+r.bottom)/2}).rect;
        if r.right<=s.left || r.left>=s.right || r.bottom<=s.top || r.top>=s.bottom {continue;}
        let (dx,dy)=vector(r,s,result.iter().filter(|a|a.screen==s).count());
        result.push(Route{hwnd:h,pid:app.pid,bounds:r,screen:s,dx,dy});
    }
    result
}
impl Plane {
    fn new(screen:RECT,all:&[Route])->Option<Self>{
        let (x,y,w,h)=(screen.left,screen.top,width(screen),height(screen));
        if w<=0 || h<=0 || w as i64*h as i64>10_000_000 {return None;}
        unsafe {
            let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP|WS_EX_LAYERED|WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TRANSPARENT|WS_EX_TOPMOST,
                w!("STATIC"),w!("Dock desktop slide"),WS_POPUP,x,y,w,h,HWND::default(),HMENU::default(),
                GetModuleHandleW(None).ok()?,None).ok()?;
            let mut plane=Self{hwnd,images:Vec::new(),hold:None};
            for &route in all.iter().rev().filter(|r|r.screen==screen) {
                if shell::window_pid(route.hwnd)!=route.pid {continue;}
                if let Ok(id)=DwmRegisterThumbnail(hwnd,route.hwnd) {plane.images.push(Image{id,route});}
            }
            if plane.images.is_empty(){return None;}
            // DWM owns all pixels. No redirection surface or screen-sized CPU bitmap.
            SetLayeredWindowAttributes(hwnd,windows::Win32::Foundation::COLORREF(0),255,LWA_ALPHA).ok()?;
            Some(plane)
        }
    }
    // A maximized client may briefly lose its live image during restore.
    // Retire only fully occluded thumbnails before handing control to Explorer.
    fn retire_covered(&mut self){
        let mut i=self.images.len();
        while i>0 {
            i-=1;
            let r=self.images[i].route;
            if self.images[i+1..].iter().any(|other| {
                let a=other.route;
                covers(a.bounds,r.bounds,r.screen) && unsafe {
                    GetWindowLongW(a.hwnd,GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0==0
                }
            }) {self.images.remove(i);}
        }
    }

    fn bridge(&mut self){
        self.retire_covered();
        let Some(front)=self.images.last() else{return};
        let s=front.route.screen;
        let mut r=front.route.bounds;
        for image in &self.images {
            let b=image.route.bounds;
            r.left=r.left.min(b.left);r.top=r.top.min(b.top);
            r.right=r.right.max(b.right);r.bottom=r.bottom.max(b.bottom);
        }
        r.left=r.left.max(s.left);r.top=r.top.max(s.top);
        r.right=r.right.min(s.right);r.bottom=r.bottom.min(s.bottom);
        if let Some(layer)=Hold::take(r){
            self.hold=Some(layer);
            self.images.clear();
            unsafe{let _=ShowWindow(self.hwnd,SW_HIDE);}
        }
    }
    // Fall back to live thumbnails when capture isn't available.
    fn fade(&self,opacity:u8){
        if let Some(layer)=&self.hold {layer.fade(opacity);return;}
        for image in &self.images {
            let props=DWM_THUMBNAIL_PROPERTIES{dwFlags:4,opacity,..Default::default()};
            unsafe{let _=DwmUpdateThumbnailProperties(image.id,&props);}
        }
    }


    fn paint(&self,pos:f32){
        for item in &self.images {
            let r=place(item.route,pos);
            let props=DWM_THUMBNAIL_PROPERTIES{dwFlags:13,rcDestination:r,opacity:255,
                fVisible:(pos<1.).into(),..Default::default()};
            unsafe{let _=DwmUpdateThumbnailProperties(item.id,&props);}
        }
    }
}
fn covers(a:RECT,b:RECT,s:RECT)->bool {
    a.left<=b.left.max(s.left) && a.top<=b.top.max(s.top)
        && a.right>=b.right.min(s.right) && a.bottom>=b.bottom.min(s.bottom)
}

#[test]
fn handoff_keeps_partially_visible_clients(){
    let s=RECT{left:-1920,top:0,right:0,bottom:1080};
    let r=RECT{left:-1600,top:10,right:-20,bottom:1090};
    assert!(covers(s,r,s));
    assert!(!covers(RECT{left:-1599,..s},r,s));
    assert!(!covers(r,s,s));
}

pub fn recent()->bool {
    LAST_SWITCH.get().is_some_and(|t|t.elapsed().as_millis()<1800)
}
pub fn active()->bool {FLIGHT.with(|v|v.try_borrow().is_ok_and(|f|f.is_some()))}
// Match the actual pre-Win+D windows, including events arriving before
// Explorer has switched foreground. Never suppress an unrelated window.
pub fn participant(h:HWND)->bool {
    RETURN.with(|routes|routes.try_borrow().is_ok_and(|routes|
        routes.iter().any(|r|r.hwnd==h && r.pid==shell::window_pid(h))))
}
pub fn cancel(){FLIGHT.take();RETURN.take();FRONT.take();}
// A different application opened from the desktop ends the round trip.
pub fn foreground_changed(h:HWND){
    if !active() && !h.0.is_null() && !crate::is_desktop(h) && FRONT.get().is_some(){
        FRONT.take();
        RETURN.take();
    }
}
pub fn toggle(){
    LAST_SWITCH.set(Some(Instant::now()));
    let mut old=FLIGHT.take();
    if let Some(f)=old.as_mut(){
        if f.handoff.is_none(){
            f.outward=!f.outward;
            f.landed=false;
            f.last=Instant::now();
            FLIGHT.set(old);
            return;
        }
        // Coalesce clicks arriving while Explorer is still restoring clients.
        f.again=!f.again;
        FLIGHT.set(old);
        return;
    }
    let foreground=unsafe{GetForegroundWindow()};
    let desktop=crate::is_desktop(foreground);
    let saved=RETURN.take();
    let returning=desktop && !saved.is_empty();
    if desktop && !returning {
        FRONT.take();
        crate::system_desktop();
        return;
    }
    let all=if returning {
        let current=shell::Shell::overview_windows(false);
        saved.into_iter().filter(|r|current.iter().any(|a|a.pid==r.pid && a.hwnd==r.hwnd)
            && unsafe{IsIconic(r.hwnd).as_bool()}).collect()
    }else{routes()};
    if !returning {
        FRONT.set(Client::read(foreground).filter(|c|c.present(&all)));
    }
    let mut planes=Vec::new();
    let mut displays=Vec::new();
    for r in all.iter().filter(|_|crate::flyout::motion()) {
        if displays.contains(&r.screen) {continue;}
        displays.push(r.screen);
        if let Some(plane)=Plane::new(r.screen,&all){planes.push(plane);}
    }
    let direct=planes.is_empty();
    let pos=if returning {1.}else{0.};
    for p in &planes {
        p.paint(pos);
        unsafe{let _=ShowWindow(p.hwnd,SW_SHOWNOACTIVATE);}
    }
    RETURN.set(all);
    if !returning || direct {crate::system_desktop();}
    if direct && !returning {return;}
    let now=Instant::now();
    FLIGHT.set(Some(Flight{planes,pos,outward:!returning,last:now,began:now,handoff:direct.then_some(now),
        outgoing_start:!returning,landed:false,again:false,input:input_stamp()}));
}
pub fn frame(interrupted:bool){
    let Some(mut f)=FLIGHT.take() else{return};
    let now=Instant::now();
    let desktop=crate::is_desktop(unsafe{GetForegroundWindow()});
    if let Some(at)=f.handoff {
        let elapsed=now.duration_since(at).as_millis();
        if interrupted || f.again || f.input!=input_stamp(){FRONT.take();}
        if elapsed>=120 && !desktop && elapsed<350 && FRONT.get().is_some_and(|c|!unsafe{IsIconic(c.hwnd)}.as_bool()){
            restore_selection(f.input);
        }
        if elapsed<210 {
            if elapsed>=130 {
                let a=((210-elapsed)*255/80) as u8;
                for p in &f.planes {p.fade(a);}
            }
            FLIGHT.set(Some(f));
        }else{
            FRONT.take();
            RETURN.take();
            if f.again && !desktop && !interrupted {drop(f);toggle();}
        }
        return;
    }
    if interrupted || (!desktop && now.duration_since(f.began).as_millis()>300) {
        RETURN.take();
        FRONT.take();
        return;
    }
    let dt=now.duration_since(f.last).as_secs_f32().min(0.045);
    f.last=now;
    f.pos=(f.pos+if f.outward {dt/0.365}else{-dt/0.345}).clamp(0.,1.);
    for p in &f.planes {p.paint(f.pos);}
    if f.outward && f.pos>=1. {return;}
    if !f.outward && f.pos<=0. && desktop {
        // Let DWM paint the endpoint. Explorer also coalesces back-to-back Win+D
        // commands while it is still minimizing the previous set.
        if !f.landed || (f.outgoing_start && now.duration_since(f.began).as_millis()<470) {
            f.landed=true;
            FLIGHT.set(Some(f));
            return;
        }

        for plane in &mut f.planes {plane.bridge();}
        crate::system_desktop();
        f.input=input_stamp();
        f.handoff=Some(Instant::now());
    }
    FLIGHT.set(Some(f));
}

#[test]
#[ignore]
fn slide_plane_live(){
    use windows::Win32::Graphics::Gdi::*;
    unsafe{
        let hwnd=CreateWindowExW(WS_EX_LAYERED|WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TOPMOST,
            w!("STATIC"),w!("Slide source"),WS_POPUP|WINDOW_STYLE(6),90,120,160,110,HWND::default(),HMENU::default(),
            GetModuleHandleW(None).unwrap(),None).unwrap();
        let mut sf=crate::gfx::Surface::new(160,110).unwrap();
        sf.pixmap().fill(tiny_skia::Color::from_rgba8(77,201,88,255));
        sf.present(hwnd,90,120);
        let _=ShowWindow(hwnd,SW_SHOWNOACTIVATE);
        DwmFlush().unwrap();
        let dc=GetDC(HWND::default());
        let at=|x|GetPixel(dc,x,155).0;
        let under=at(430);
        let r=Route{hwnd,pid:std::process::id(),bounds:RECT{left:90,top:120,right:250,bottom:230},
            screen:display::Display::primary().rect,dx:300,dy:0};
        let plane=Plane::new(r.screen,&[r]).unwrap();
        plane.paint(0.5);
        let _=ShowWindow(plane.hwnd,SW_SHOWNOACTIVATE);
        for _ in 0..5 {let _=DwmFlush();}
        let (source,copy,back)=(at(110),at(320),at(430));
        let hit=WindowFromPoint(POINT{x:320,y:155})==plane.hwnd;
        let layer=Hold::take(RECT{left:245,top:120,right:390,bottom:230}).unwrap();
        plane.paint(1.);
        for _ in 0..4 {let _=DwmFlush();}
        let held=at(320);
        let blocked=WindowFromPoint(POINT{x:320,y:155})==layer.0;
        layer.fade(128);
        drop(layer);
        println!("source {source:x} copy {copy:x} background {under:x} -> {back:x} intercepted={hit}");
        ReleaseDC(HWND::default(),dc);
        drop(plane);
        let _=DestroyWindow(hwnd);
        assert_eq!(source,copy);
        assert_eq!(held,copy);
        assert!(!blocked);
        assert_eq!(under,back);
        assert!(!hit);
    }
}

#[test]
fn slides_are_reversible_and_clear_each_monitor(){
    for origin in [-1920,0,1920] {
        let s=RECT{left:origin,top:-120,right:origin+1920,bottom:960};
        for (n,(x,y)) in [(0,0),(0,0),(0,0),(0,0),(-600,80),(600,50),(0,300),(10,-300)].into_iter().enumerate(){
            let r=RECT{left:origin+300+x,right:origin+1620+x,top:40+y,bottom:800+y};
            let (dx,dy)=vector(r,s,n);
            let route=Route{hwnd:HWND::default(),pid:1,bounds:r,screen:s,dx,dy};
            let end=place(route,1.);
            assert!(end.left>=1920 || end.right<=0 || end.top>=1080 || end.bottom<=0);
            assert_eq!(place(route,0.).left,r.left-origin);
            for i in 0..=64 {
                let t=i as f32/64.;
                assert_eq!(place(route,t),place(route,1.-(1.-t)));
                assert_eq!(width(place(route,t)),width(r));
            }
        }
    }
}
