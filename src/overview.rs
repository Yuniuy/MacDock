//! On-demand window overview. Only the visible page owns DWM thumbnails.
use crate::{gfx, shell, spaces::Spaces};
use windows::core::GUID;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetCapture,ReleaseCapture};
use tiny_skia::{Color, FillRule, Paint, Pixmap, PixmapPaint, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND,POINT,RECT,LPARAM,WPARAM,LRESULT};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use std::time::Instant;

thread_local! {
    static VIEW: std::cell::RefCell<Option<View>> = const { std::cell::RefCell::new(None) };
}
struct Thumb(isize);

// The live thumbnail is owned by a click-through overlay. Never hide, resize
// or change the opacity of another process's window, even for a single frame.
thread_local! {
    static OPENING:std::cell::RefCell<Option<Opening>>=const{std::cell::RefCell::new(None)};
}
struct Opening{
    overlay:HWND, source:HWND, pid:u32, thumb:Option<Thumb>,
    from:RECT, to:RECT, started:Instant,
}
impl Drop for Opening{
    fn drop(&mut self){
        self.thumb.take();
        unsafe{let _=DestroyWindow(self.overlay);}
    }
}
fn opening_rect(a:RECT,b:RECT,progress:f32)->RECT{
    let k=crate::gfx::reveal(progress);
    let mix=|s:i32,e:i32| (s as f32+(e-s) as f32*k).round() as i32;
    rect(mix(a.left,b.left),mix(a.top,b.top),mix(width(a),width(b)),mix(height(a),height(b)))
}
impl Opening{
    fn step(&self)->bool{
        let p=self.started.elapsed().as_secs_f32()/0.285;
        let Some(t)=&self.thumb else{return false};
        unsafe{
            if p>=1. || shell::window_pid(self.source)!=self.pid || IsIconic(self.source).as_bool()
                || !IsWindowVisible(self.source).as_bool() || GetForegroundWindow()!=self.source{return false;}
            let opacity=(245.*(0.5+p*4.).min(1.)*((1.-p)*5.).min(1.)) as u8;
            let props=DWM_THUMBNAIL_PROPERTIES{dwFlags:13,rcDestination:opening_rect(self.from,self.to,p),opacity,fVisible:true.into(),..Default::default()};
            DwmUpdateThumbnailProperties(t.0,&props).is_ok()
        }
    }
}
pub fn opening()->bool{OPENING.with(|v|v.try_borrow().is_ok_and(|v|v.is_some()))}
pub fn opening_frame(cancel:bool){
    OPENING.with(|cell|{
        let old=cell.borrow_mut().take();
        if let Some(o)=old{
            if !cancel && o.step(){*cell.borrow_mut()=Some(o);}
        }
    });
}
pub fn expand(source:HWND,pid:u32,from:RECT){
    if with(|_|()).is_some() || !crate::flyout::motion() || pid==0 || shell::window_pid(source)!=pid{return;}
    unsafe{
        let mut target=RECT::default();
        if GetForegroundWindow()!=source || IsIconic(source).as_bool() || GetWindowRect(source,&mut target).is_err()
            || width(target)<120 || height(target)<80 || width(from)<1 || height(from)<1{return;}
        let (x,y)=(from.left.min(target.left),from.top.min(target.top));
        let (w,h)=(from.right.max(target.right)-x,from.bottom.max(target.bottom)-y);
        if w<=0 || h<=0 || w as i64*h as i64>10_000_000{return;}
        let local=|r:RECT|rect(r.left-x,r.top-y,width(r),height(r));
        let Ok(overlay)=CreateWindowExW(WS_EX_LAYERED|WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TRANSPARENT|WS_EX_TOPMOST,
            w!("STATIC"),w!("Dock expansion"),WS_POPUP,x,y,w,h,HWND::default(),HMENU::default(),GetModuleHandleW(None).unwrap_or_default(),None) else{return};
        let mut o=Opening{overlay,source,pid,from:local(from),to:local(target),started:Instant::now(),thumb:None};
        let Ok(id)=DwmRegisterThumbnail(overlay,source) else{return};
        o.thumb=Some(Thumb(id));
        let Some(mut sf)=gfx::Surface::new(w as u32,h as u32) else{return};
        sf.bytes().fill(0);sf.present(overlay,x,y);drop(sf);
        o.started=Instant::now();
        if !o.step(){return;}
        let _=ShowWindow(overlay,SW_SHOWNOACTIVATE);
        OPENING.with(|v|{v.replace(Some(o));});
    }
}
#[test]
fn expansion_geometry(){
    let a=rect(500,900,34,34);let b=rect(-500,40,1200,700);
    assert_eq!(opening_rect(a,b,0.),a);
    assert_eq!(opening_rect(a,b,1.),b);
    for i in 1..=240 {assert!(width(opening_rect(a,b,i as f32/240.))>=width(opening_rect(a,b,(i-1) as f32/240.)));}
}
#[test]
#[ignore]
fn expansion_live(){
    unsafe{
        let h=CreateWindowExW(WS_EX_TOOLWINDOW|WS_EX_LAYERED,w!("STATIC"),w!("Expansion test"),WS_POPUP,
            80,90,500,340,HWND::default(),HMENU::default(),GetModuleHandleW(None).unwrap(),None).unwrap();
        let mut source=gfx::Surface::new(500,340).unwrap();
        source.pixmap().fill(Color::from_rgba8(45,220,10,255));
        source.present(h,80,90);
        let _=ShowWindow(h,SW_SHOW);let _=ShowWindow(h,SW_SHOW);
        let _=SetForegroundWindow(h);
        DwmFlush().unwrap();
        assert!(IsWindowVisible(h).as_bool());
        assert_eq!(GetForegroundWindow(),h);
        let mut original=RECT::default();GetWindowRect(h,&mut original).unwrap();
        let mut visible=0;
        for _ in 0..3 {
            expand(h,std::process::id(),rect(550,650,40,40));
            let overlay=OPENING.with(|v|v.borrow().as_ref().unwrap().overlay);
            let mut steps=0;
            while opening() && steps<500 {
                DwmFlush().unwrap();
                if let Some((x,y))=OPENING.with(|v|v.borrow().as_ref().map(|o|{
                    let r=opening_rect(o.from,o.to,o.started.elapsed().as_secs_f32()/0.285);
                    (80+(r.left+r.right)/2,90+(r.top+r.bottom)/2)
                })){
                    if y>470 && y<610 {
                        use windows::Win32::Graphics::Gdi::{GetDC,ReleaseDC,GetPixel};
                        let dc=GetDC(HWND::default());
                        let c=GetPixel(dc,x,y).0;
                        ReleaseDC(HWND::default(),dc);
                        if (c>>8)&255>160 && (c&255)<85 && ((c>>16)&255)<100 {visible+=1;}
                    }
                }
                opening_frame(false);steps+=1;
            }
            assert!(steps>3 && !IsWindow(overlay).as_bool());
            let mut after=RECT::default();GetWindowRect(h,&mut after).unwrap();
            assert_eq!(original,after);
        }
        let _=DestroyWindow(h);
        println!("visible moving samples: {visible}");assert!(visible>0);
    }
}

impl Drop for Thumb {
    fn drop(&mut self) { unsafe { let _=DwmUnregisterThumbnail(self.0); } }
}
// A small independent thumbnail travels beyond the overview's monitor.
// Position changes reuse the same DWM registration and allocate no screen-sized bitmap.
struct DragPreview { hwnd:HWND, thumb:Option<Thumb>, size:(i32,i32) }
impl Drop for DragPreview {
    fn drop(&mut self){self.thumb.take();unsafe{let _=DestroyWindow(self.hwnd);}}
}
impl DragPreview {
    fn new(source:HWND,pid:u32)->Option<Self>{
        if pid==0 || shell::window_pid(source)!=pid{return None;}
        unsafe{
            let hwnd=CreateWindowExW(WS_EX_LAYERED|WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TRANSPARENT|WS_EX_TOPMOST,
                w!("STATIC"),w!("Overview drag"),WS_POPUP,0,0,1,1,HWND::default(),HMENU::default(),GetModuleHandleW(None).ok()?,None).ok()?;
            let mut v=Self{hwnd,thumb:None,size:(0,0)};
            v.thumb=Some(Thumb(DwmRegisterThumbnail(hwnd,source).ok()?));
            Some(v)
        }
    }
    fn follow(&mut self,p:POINT,source:RECT){
        let scale=crate::display::at_point(p).scale.clamp(0.75,4.);
        let r=fit(rect(0,0,(122.*scale) as i32,(80.*scale) as i32),width(source),height(source));
        let (w,h)=(width(r),height(r));
        let (x,y)=(p.x-w/2,p.y+(10.*scale) as i32);
        unsafe{
            if self.size!=(w,h) {
                let Some(mut surface)=gfx::Surface::new(w as u32,h as u32) else{return};
                surface.bytes().fill(0);
                surface.present(self.hwnd,x,y);
                let props=DWM_THUMBNAIL_PROPERTIES{dwFlags:13,rcDestination:rect(0,0,w,h),opacity:218,fVisible:true.into(),..Default::default()};
                if let Some(t)=&self.thumb {if DwmUpdateThumbnailProperties(t.0,&props).is_err(){return;}}
                self.size=(w,h);
                let _=ShowWindow(self.hwnd,SW_SHOWNOACTIVATE);
            } else {
                let _=SetWindowPos(self.hwnd,HWND_TOPMOST,x,y,0,0,SWP_NOACTIVATE|SWP_NOSIZE);
            }
        }
    }
}
struct Card {
    image: Option<Thumb>, still: Option<Pixmap>, start: RECT, end: RECT,
}
struct View {
    hwnd: HWND, screen: RECT, scale: i32, surface: gfx::Surface, wallpaper: Option<Pixmap>,
    windows: Vec<shell::AppWindow>, cards: Vec<Card>, selected: usize, page: usize,
    cols: usize, cap: usize, began: Instant, moving: bool, preview: bool,
    names:std::collections::HashMap<GUID,String>, hover_space:Option<usize>, edit:Option<(usize,Vec<u16>)>,
    exiting:Option<Action>, controls: Vec<(RECT,Action)>,
    ids: Vec<GUID>, current: GUID, first:usize, layout:Vec<(GUID,HWND,u32)>,
    minis:Vec<(GUID,RECT,Option<Thumb>)>, ghost:Option<DragPreview>,
    drag:Option<(usize,i32,i32,bool)>, failed:bool,
}
#[derive(Clone,Copy)]
enum Action { Remove(GUID,GUID), Dismiss, Space(usize), New, Scroll(i32), Pick(HWND,u32), Cancel, Keys(&'static [u8]), Page(i32) }
fn rect(x:i32,y:i32,w:i32,h:i32)->RECT { RECT{left:x,top:y,right:x+w,bottom:y+h} }
fn width(r:RECT)->i32 { r.right-r.left }
fn height(r:RECT)->i32 { r.bottom-r.top }
fn inside(r:RECT,x:i32,y:i32)->bool { x>=r.left && x<r.right && y>=r.top && y<r.bottom }
fn fit(box_:RECT, w:i32,h:i32)->RECT {
    let k=(width(box_) as f64/w.max(1) as f64).min(height(box_) as f64/h.max(1) as f64);
    let (a,b)=((w as f64*k).round() as i32,(h as f64*k).round() as i32);
    rect(box_.left+(width(box_)-a)/2,box_.top+(height(box_)-b)/2,a.max(1),b.max(1))
}
fn grid(w:i32,h:i32,n:usize,u:i32)->(usize,Vec<RECT>) {
    if n==0 {return (1,Vec::new());}
    let head=115*u;
    let room=(h-head-52*u).max(1);
    let gap=22*u;
    let cols=(1..=n).max_by_key(|&c| {
        let a=(w-2*gap)/c as i32-gap;
        let b=room/n.div_ceil(c) as i32-gap-24*u;
        (a.min(b*16/10),-(c as i32*n.div_ceil(c) as i32))
    }).unwrap();
    let cw=(w-2*gap)/cols as i32;
    let ch=room/n.div_ceil(cols) as i32;
    let cells=(0..n).map(|i|{
        let row=i/cols;
        let count=(n-row*cols).min(cols) as i32;
        rect((w-count*cw)/2+(i%cols) as i32*cw+gap/2, head+row as i32*ch+gap/2,
            (cw-gap).max(1),(ch-gap-24*u).max(1))
    }).collect();
    (cols,cells)
}
pub(crate) fn panel(pm:&mut tiny_skia::PixmapMut,r:RECT,radius:f32,c:[u8;4]) {
    if let Some(path)=gfx::rrect(r.left as f32,r.top as f32,width(r) as f32,height(r) as f32,radius) {
        let mut p=Paint::default();
        p.set_color_rgba8(c[2],c[1],c[0],c[3]);
        pm.fill_path(&path,&p,FillRule::Winding,Transform::identity(),None);
    }
}
pub(crate) fn label(pm:&mut tiny_skia::PixmapMut, text:&str, x:i32,y:i32,px:i32,limit:i32){
    let f=gfx::Font {face:gfx::ui_face(), px,weight:500};
    let mut t:String=text.chars().take(80).collect();
    while t.len()>3 && gfx::smooth_text_width(&t,f)>limit.max(1) as f64 {
        let len=t.chars().count();
        if len<4 {break;}
        t=t.chars().take(len*3/4-1).collect::<String>()+"…";
    }
    if let Some(img)=gfx::smooth_text(&t,f) {
        gfx::blit_over(pm,&img,x-img.width() as i32/2,y-img.height() as i32/2);
    }
}
// Reserve room for always-on-top strips such as lyrics. Leave their windows alone.
fn control_center(screen:RECT, u:i32) -> i32 {
    let w=width(screen);
    let center=w/2;
    if w < 1120*u { return center; }
    unsafe {
        let mut current=GetTopWindow(HWND::default());
        for _ in 0..48 {
            let Ok(h)=current else { break };
            current=GetWindow(h,GW_HWNDNEXT);
            let ex=GetWindowLongPtrW(h,GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOPMOST.0 == 0 {break;}
            if !IsWindowVisible(h).as_bool() || shell::window_pid(h)==std::process::id() {continue;}
            let mut r=RECT::default();
            if GetWindowRect(h,&mut r).is_err() || height(r)>240*u || r.top>=screen.top+100*u ||
                r.bottom<=screen.top+10*u || r.left>=screen.left+center+176*u ||
                r.right<=screen.left+center-176*u {continue;}
            if r.left-screen.left>400*u {return 200*u;}
            if screen.right-r.right>400*u {return w-200*u;}
        }
    }
    center
}

impl View {
    fn manage(&mut self,key:usize)->Option<Action>{
        let i=self.hover_space?;
        let id=*self.ids.get(i)?;
        let api=Spaces::read()?;
        if api.ids()!=self.ids || api.current!=self.current {self.failed=true;self.draw();return None;}
        match key {
            113=>{self.edit=Some((i,Vec::new()));}
            46 if self.ids.len()>1=>return Some(Action::Remove(id,self.current)),
            37|39=>{
                let j=if key==37{i.saturating_sub(1)}else{(i+1).min(self.ids.len()-1)};
                if i!=j && api.reorder(id,j) {
                    if let Some(api)=Spaces::read(){
                        self.ids=api.ids();
                        self.names=api.names();
                        self.hover_space=self.ids.iter().position(|v|*v==id);
                        self.first=j.saturating_sub(1);
                        self.strip();
                    }
                }
            }
            _=>{}
        }
        self.draw();
        None
    }
    fn typing(&mut self,ch:usize){
        let Some((i,s))=&mut self.edit else{return};
        match ch {
            8=>{if s.pop().is_some_and(|v|(0xdc00..=0xdfff).contains(&v)){s.pop();}}
            13=>{
                let name=String::from_utf16_lossy(s);
                let id=self.ids[*i];
                if !name.trim().is_empty(){
                    self.failed=!Spaces::read().is_some_and(|api|api.rename(id,name.trim()));
                    if !self.failed {self.names.insert(id,name.trim().to_owned());}
                }
                self.edit=None;
            }
            27=>self.edit=None,
            32..=65535 if s.len()<32=>s.push(ch as u16),
            _=>return
        }
        self.draw();
    }
    fn strip(&mut self) {
        self.minis.clear();
        self.controls.retain(|(_,a)|matches!(a,Action::Page(_)));
        let u=self.scale;
        let mid=control_center(self.screen,u);
        let room=2*mid.min(width(self.screen)-mid)/u;
        let n=self.ids.len();
        if n==0 {
            for (i,k) in [Action::Keys(&[0x5b,0x11,0x25]),Action::Keys(&[0x5b,0x09]),Action::Keys(&[0x5b,0x11,0x27]),Action::New].into_iter().enumerate(){
                self.controls.push((rect(mid+(i as i32*76-144)*u,29*u,66*u,44*u),k));
            }
            return;
        }
        let count=((room-112)/144).clamp(1,8) as usize;
        let visible=n.min(count);
        self.first=self.first.min(n-visible);
        let left=mid-(visible as i32*144+44)*u/2;
        if self.first>0 {self.controls.push((rect(left-34*u,30*u,30*u,40*u),Action::Scroll(-1)));}
        for i in self.first..self.first+visible {
            let r=rect(left+(i-self.first) as i32*144*u,9*u,132*u,72*u);
            self.controls.push((r,Action::Space(i)));
            for &(id,h,pid) in self.layout.iter().filter(|v|v.0==self.ids[i]).take(5).collect::<Vec<_>>().into_iter().rev(){
                let mut b=RECT::default();
                unsafe {
                    if shell::window_pid(h)!=pid || IsIconic(h).as_bool() || GetWindowRect(h,&mut b).is_err(){continue;}
                    let screen=crate::display::at_point(POINT{x:(b.left+b.right)/2,y:(b.top+b.bottom)/2}).rect;
                    let sx=|x:i32|r.left+4*u+((x-screen.left).clamp(0,width(screen)) as i64*124*u as i64/width(screen).max(1) as i64) as i32;
                    let sy=|y:i32|r.top+4*u+((y-screen.top).clamp(0,height(screen)) as i64*64*u as i64/height(screen).max(1) as i64) as i32;
                    let dst=rect(sx(b.left),sy(b.top),sx(b.right)-sx(b.left),sy(b.bottom)-sy(b.top));
                    if width(dst)<2 || height(dst)<2 {continue;}
                    let thumb=DwmRegisterThumbnail(self.hwnd,h).ok().map(Thumb);
                    if let Some(t)=&thumb {
                        let p=DWM_THUMBNAIL_PROPERTIES{dwFlags:13,rcDestination:dst,opacity:255,fVisible:true.into(),..Default::default()};
                        let _=DwmUpdateThumbnailProperties(t.0,&p);
                    }
                    self.minis.push((id,dst,thumb));
                }
            }
        }
        let x=left+visible as i32*144*u;
        self.controls.push((rect(x,25*u,42*u,42*u),Action::New));
        if self.first+visible<n {self.controls.push((rect(x+46*u,30*u,30*u,40*u),Action::Scroll(1)));}
    }
    fn scroll(&mut self,d:i32){
        self.hover_space=None;
        self.first=self.first.saturating_add_signed(d as isize);
        self.strip();
        self.draw();
    }
    fn drop_card(&mut self,index:usize,target:Action)->bool{
        let Some(w)=self.windows.get(index) else{return false};
        let (h,pid)=(w.hwnd,w.pid);
        let Some(s)=Spaces::read() else{return false};
        if self.current!=s.current || s.of(h)!=Some(s.current) || shell::window_pid(h)!=pid{return false;}
        let dest=match target{
            Action::Space(i)=>self.ids[i],
            Action::New=>{
                let Some(g)=s.create() else{return false};
                self.ids.push(g);
                self.hover_space=None;
                self.first=self.ids.len()-1;
                g
            }
            _=>return false
        };
        if dest==s.current {return true;}
        let Some(api)=Spaces::read() else{return false};
        self.ids=api.ids();
        if api.current!=self.current || !api.move_to(h,pid,dest) || api.of(h)!=Some(dest){self.strip();return false;}
        self.windows.remove(index);
        for v in &mut self.layout {if v.1==h && v.2==pid {v.0=dest;}}
        self.selected=self.selected.min(self.windows.len().saturating_sub(1));
        self.page=self.selected/self.cap;
        self.load();
        true
    }
    fn load(&mut self) {
        self.cards.clear();
        let base=self.page*self.cap;
        let end=(base+self.cap).min(self.windows.len());
        let wins=&mut self.windows[base..end];
        // Preserve proximity within each grid row, without changing page membership.
        let focus=wins.get(self.selected.saturating_sub(base)).map(|w|w.hwnd);
        let center=|w:&shell::AppWindow|{
            let mut r=RECT::default();
            unsafe{if IsIconic(w.hwnd).as_bool() || GetWindowRect(w.hwnd,&mut r).is_err(){return (i32::MAX,i32::MAX);}}
            ((r.left+r.right)/2,(r.top+r.bottom)/2)
        };
        let (columns,cells)=grid(width(self.screen),height(self.screen),wins.len(),self.scale);
        wins.sort_by_cached_key(|w|center(w).1);
        for row in wins.chunks_mut(columns){row.sort_by_cached_key(|w|center(w).0);}
        if let Some(i)=wins.iter().position(|w|Some(w.hwnd)==focus){self.selected=base+i;}
        self.cols=columns;
        for (win,cell) in wins.iter().zip(cells) {
            let mut start=RECT::default();
            let mut still=None;
            let mut image=None;
            let mut size=(16,10);
            unsafe {
                if shell::window_pid(win.hwnd)==win.pid {
                    if !IsIconic(win.hwnd).as_bool() {
                        let _=GetWindowRect(win.hwnd,&mut start);
                        if let Ok(id)=DwmRegisterThumbnail(self.hwnd,win.hwnd) {
                            let thumb=Thumb(id);
                            if let Ok(s)=DwmQueryThumbnailSourceSize(id) {
                                if s.cx>0 && s.cy>0 { size=(s.cx,s.cy); image=Some(thumb); }
                            }
                        }
                    } else {
                        still=crate::genie::overview_picture(win.hwnd);
                        if let Some(p)=&still {size=(p.width() as i32,p.height() as i32);}
                    }
                }
            }
            let end=fit(cell,size.0,size.1);
            if width(start)<1 || height(start)<1 || start.left>=self.screen.right || start.right<=self.screen.left ||
                start.top>=self.screen.bottom || start.bottom<=self.screen.top {
                start=rect((end.left+end.right)/2,height(self.screen)-20,8,6);
            } else {
                start=rect(start.left-self.screen.left,start.top-self.screen.top,width(start),height(start));
            }
            self.cards.push(Card{image,still,start,end});
        }
        // Redistribute horizontal whitespace around portrait and landscape windows.
        for row in self.cards.chunks_mut(columns) {
            let gap=28*self.scale;
            let span=row.iter().map(|c|width(c.end)).sum::<i32>()+gap*(row.len()-1) as i32;
            if span+2*gap>width(self.screen) {continue;}
            let mut left=(width(self.screen)-span)/2;
            for c in row {
                let w=width(c.end);
                c.end.left=left;
                c.end.right=left+w;
                left+=w+gap;
            }
        }
        self.controls.clear();
        let (w,h,u)=(width(self.screen),height(self.screen),self.scale);
        self.strip();
        if self.windows.len()>self.cap {
            let center=w/2;
            self.controls.extend([(rect(center-114*u,h-46*u,40*u,32*u),Action::Page(-1)),
                (rect(center+74*u,h-46*u,40*u,32*u),Action::Page(1))]);
        }
        self.draw();
    }
    fn zoom(&self)->Option<RECT> {
        if !self.preview {return None;}
        let r=self.cards.get(self.selected%self.cap)?.end;
        let u=self.scale;
        Some(fit(rect(32*u,120*u,(width(self.screen)-64*u).max(1),(height(self.screen)-200*u).max(1)),width(r),height(r)))
    }
    fn draw(&mut self) {
        let zoom=self.zoom();
        let (w,h,u)=(width(self.screen),height(self.screen),self.scale);
        let mut pm=self.surface.pixmap();
        pm.fill(Color::from_rgba8(51,35,25,255));
        if let Some(img)=&self.wallpaper {
            let transform=Transform::from_scale(w as f32/img.width() as f32,h as f32/img.height() as f32);
            pm.draw_pixmap(0,0,img.as_ref(),&PixmapPaint{opacity:0.56,quality:tiny_skia::FilterQuality::Bilinear,..Default::default()},transform,None);
        }
        panel(&mut pm,rect(0,0,w,108*u),0.1,[12,17,28,144]);
        for (r,action) in &self.controls {
            let center=(r.left+r.right)/2;
            let hot=self.drag.is_some_and(|d|d.3 && inside(*r,d.1,d.2));
            if let Action::Space(i)=*action {
                let id=self.ids[i];
                let edge=if hot || self.hover_space==Some(i) {[135,238,182,255]} else if id==self.current {[111,193,255,255]} else {[255,255,255,85]};
                panel(&mut pm,*r,8.*u as f32,edge);
                panel(&mut pm,rect(r.left+2*u,r.top+2*u,128*u,68*u),6.*u as f32,[28,37,55,255]);
                if let Some(img)=&self.wallpaper {
                    let tr=Transform::from_scale((124*u) as f32/img.width() as f32,(64*u) as f32/img.height() as f32)
                        .post_translate((r.left+4*u) as f32,(r.top+4*u) as f32);
                    pm.draw_pixmap(0,0,img.as_ref(),&PixmapPaint::default(),tr,None);
                }
                for (_,dst,_) in self.minis.iter().filter(|m|m.0==id) {
                    panel(&mut pm,*dst,2.*u as f32,[196,213,241,190]);
                    panel(&mut pm,rect(dst.left,dst.top,width(*dst),3*u),1.,[60,76,99,214]);
                }
                let mut title=self.names.get(&id).cloned().unwrap_or_else(||format!("桌面 {}",i+1));
                if let Some((_,buf))=self.edit.as_ref().filter(|v|v.0==i){
                    title=format!("{}│",String::from_utf16_lossy(buf));
                    panel(&mut pm,rect(center-65*u,83*u,130*u,22*u),5.,[58,99,145,255]);
                }
                label(&mut pm,&title,center,94*u,12*u,126*u);
            } else {
                let text=match action { Action::New=>"+",Action::Keys([0x5b,0x09])=>crate::i18n::t("Task View"),Action::Scroll(-1)|Action::Page(-1)|Action::Keys([_,_,0x25])=>"‹",_=>"›" };
                panel(&mut pm,*r,15.*u as f32,if hot {[80,175,230,190]} else {[255,255,255,39]});
                label(&mut pm,text,center,(r.top+r.bottom)/2,if matches!(action,Action::Keys([0x5b,0x09])){12*u}else{23*u},56*u);
            }
        }
        let base=self.page*self.cap;
        for (i,c) in self.cards.iter().enumerate() {
            if self.exiting.is_some() || self.moving && c.image.is_some() {continue;}
            let active=base+i==self.selected;
            if !active && zoom.is_some(){continue;}
            let r=zoom.unwrap_or(c.end);
            let b=if active {3*u} else {u};
            panel(&mut pm,rect(r.left-b,r.top-b,width(r)+2*b,height(r)+2*b),4.*u as f32,
                if active {[105,189,255,255]} else {[255,255,255,64]});
            panel(&mut pm,r,3.*u as f32,[28,34,49,255]);
            if let Some(img)=&c.still {
                let tr=Transform::from_scale(width(r) as f32/img.width() as f32,height(r) as f32/img.height() as f32)
                    .post_translate(r.left as f32,r.top as f32);
                pm.draw_pixmap(0,0,img.as_ref(),&PixmapPaint{quality:tiny_skia::FilterQuality::Bilinear,..Default::default()},tr,None);
            } else if c.image.is_none() {
                label(&mut pm,"暂无预览",(r.left+r.right)/2,(r.top+r.bottom)/2,13*u,width(r));
            }
            if !active && c.image.is_some(){continue;}
            let name=&self.windows[base+i].title;
            let x=(r.left+r.right)/2;
            let limit=width(r).min(360*u).max(44*u);
            let tw=(gfx::smooth_text_width(name,gfx::Font{face:gfx::ui_face(),px:13*u,weight:500}) as i32).min(limit)+24*u;
            panel(&mut pm,rect(x-tw/2,r.bottom+6*u,tw,24*u),11.*u as f32,[10,15,25,192]);
            label(&mut pm,name,x,r.bottom+18*u,13*u,limit);
        }
        if self.windows.is_empty() { label(&mut pm,"没有打开的窗口",w/2,h/2,18*u,w); }
        let hint=if self.preview {"← → 切换窗口     空格或 Esc 收起     Enter 打开".into()} else if self.edit.is_some() {"输入新名称     Enter 保存     Esc 取消".into()} else if self.hover_space.is_some() && self.drag.is_none() {"F2 重命名     Ctrl + ← → 排序     Delete 移除非当前桌面".into()} else if self.failed {"窗口无法移动，请检查权限或桌面状态".to_string()} else if self.windows.len()>self.cap {format!("{} / {}",self.page+1,self.windows.len().div_ceil(self.cap))}
            else {"拖到上方桌面或 ＋ 移动窗口     右键或空格预览     Enter 打开     Esc 返回".to_string()};
        label(&mut pm,&hint,w/2,h-30*u,13*u,w);
        self.surface.present(self.hwnd,self.screen.left,self.screen.top);
        if self.moving {self.began=Instant::now();}
        self.animate();
    }
    fn animate(&mut self) {
        let leaving=self.exiting.is_some();
        let switching=matches!(self.exiting,Some(Action::Space(_)));
        let duration=if switching {0.165} else if leaving {0.19} else {0.26};
        let progress=if self.moving {(self.began.elapsed().as_secs_f32()/duration).min(1.)} else {1.};
        let t=crate::gfx::reveal(if leaving {1.-progress} else {progress});
        let lerp=|a:i32,b:i32| (a as f32+(b-a) as f32*t).round() as i32;
        let zoom=self.zoom();
        for (i,c) in self.cards.iter().enumerate() {
            let Some(thumb)=&c.image else {continue};
            let visible=zoom.is_none() || i==self.selected%self.cap;
            let (mut a,b)=(c.start,zoom.unwrap_or(c.end));
            if switching {
                if let Some((r,_))=self.controls.iter().find(|(_,act)|matches!(act,Action::Space(i) if self.ids[*i]==self.current)){
                    a=rect(r.left+b.left*width(*r)/width(self.screen),r.top+b.top*height(*r)/height(self.screen),
                        (width(b)*width(*r)/width(self.screen)).max(1),(height(b)*height(*r)/height(self.screen)).max(1));
                }
            }
            let dst=RECT{left:lerp(a.left,b.left),top:lerp(a.top,b.top),right:lerp(a.right,b.right),bottom:lerp(a.bottom,b.bottom)};
            let props=DWM_THUMBNAIL_PROPERTIES{dwFlags:1|4|8,rcDestination:dst,opacity:if switching {(255.*t) as u8}else{255},fVisible:visible.into(),..Default::default()};
            unsafe { let _=DwmUpdateThumbnailProperties(thumb.0,&props); }
        }
        if progress>=1. && self.moving {
            self.moving=false;
            if !leaving {self.draw();}
        }
    }
    fn select(&mut self,i:usize) {
        if i==self.selected || i>=self.windows.len(){return;}
        if self.moving {
            self.moving=false;
            unsafe { let _=KillTimer(self.hwnd,1); }
        }
        self.selected=i;
        if self.page!=i/self.cap {self.page=i/self.cap; self.load();}
        else {self.draw();}
    }
    fn page_by(&mut self,d:i32){
        let pages=self.windows.len().div_ceil(self.cap);
        if pages>1 { self.select((self.page as i32+d).rem_euclid(pages as i32) as usize*self.cap); }
    }
    fn pick(&self,i:usize)->Option<Action>{
        self.windows.get(i).map(|w|Action::Pick(w.hwnd,w.pid))
    }
    fn event(&mut self,msg:u32,wp:usize,lp:isize)->Option<Action> {
        if self.exiting.is_some() && !matches!(msg,WM_ACTIVATE|WM_CLOSE|WM_DISPLAYCHANGE|WM_DPICHANGED){return None;}
        if self.edit.is_some() {
            match msg {
                WM_CHAR=>{self.typing(wp);return None;}
                WM_KEYDOWN|WM_MOUSEMOVE|WM_MOUSEWHEEL=>return None,
                WM_LBUTTONDOWN=>{self.edit=None;self.draw();}
                _=>{}
            }
        }
        match msg {
            WM_CLOSE|WM_DISPLAYCHANGE|WM_DPICHANGED=>return Some(Action::Cancel),
            WM_ACTIVATE if wp&65535==0=>return Some(Action::Cancel),
            WM_CAPTURECHANGED|WM_CANCELMODE=>{
                if self.drag.take().is_some(){self.ghost=None;unsafe{if msg==WM_CANCELMODE{let _=ReleaseCapture();}}self.draw();}
            }
            WM_RBUTTONUP if self.drag.is_none() && self.edit.is_none()=>{
                let (x,y)=(lp as i16 as i32,(lp>>16) as i16 as i32);
                if self.preview {self.preview=false;}
                else if let Some(i)=self.cards.iter().position(|c|inside(c.end,x,y)){
                    self.selected=self.page*self.cap+i;
                    self.preview=true;
                    self.hover_space=None;
                }else{return None;}
                self.moving=false;
                self.draw();
            }
            WM_MOUSEWHEEL=>{
                let d=-((wp>>16) as i16 as i32).signum();
                if self.preview && !self.windows.is_empty() {
                    self.select((self.selected as i32+d).rem_euclid(self.windows.len() as i32) as usize);
                    return None;
                }
                if (lp>>16) as i16 as i32-self.screen.top<108*self.scale && self.ids.len()>1 {self.scroll(d);}
                else if self.drag.is_none(){self.page_by(d);}
            }
            WM_LBUTTONDOWN|WM_MOUSEMOVE|WM_LBUTTONUP=>{
                let (x,y)=(lp as i16 as i32,(lp>>16) as i16 as i32);
                if let Some(r)=self.zoom(){
                    if msg==WM_LBUTTONUP {
                        if inside(r,x,y){return self.pick(self.selected);}
                        self.preview=false;
                        self.draw();
                    }
                    return None;
                }
                let card=self.cards.iter().position(|c|inside(c.end,x,y));
                let hit=|v:&Self,x,y|v.controls.iter().position(|(r,_)|inside(*r,x,y));
                let target=hit(self,x,y).map(|i|self.controls[i].1);
                if msg==WM_MOUSEMOVE && self.drag.is_none(){
                    let hover=if let Some(Action::Space(i))=target {Some(i)}else{None};
                    if self.hover_space!=hover {self.hover_space=hover;if !self.moving{self.draw();}}
                }
                if let Some((i,a,b,active))=self.drag {
                    if msg==WM_LBUTTONUP {
                        self.drag=None;
                        self.ghost=None;
                        unsafe{let _=ReleaseCapture();}
                        if !active && card==Some(i){return self.pick(self.page*self.cap+i);}
                        if active && !inside(rect(0,0,width(self.screen),height(self.screen)),x,y) {
                            let win=&self.windows[self.page*self.cap+i];
                            let point=POINT{x:self.screen.left+x,y:self.screen.top+y};
                            if move_monitor(win.hwnd,win.pid,point,self.screen){return Some(Action::Dismiss);}
                            self.failed=true;
                        }
                        if let Some(t @ (Action::Space(_)|Action::New))=target {
                            if active && self.drop_card(self.page*self.cap+i,t){self.draw();return None;}
                            self.failed=active;
                        }
                        self.draw();
                    } else if active || (x-a).abs().max((y-b).abs())>=5*self.scale {
                        let redraw=!active || hit(self,a,b)!=hit(self,x,y);
                        self.drag=Some((i,x,y,true));
                        if !active {
                            let win=&self.windows[self.page*self.cap+i];
                            self.ghost=DragPreview::new(win.hwnd,win.pid);
                        }
                        if redraw {self.draw();}
                        if let Some(t)=&mut self.ghost {
                            t.follow(POINT{x:x+self.screen.left,y:y+self.screen.top},self.cards[i].end);
                        }
                    }
                } else if msg==WM_LBUTTONUP {
                    if let Some(Action::Scroll(d))=target {self.scroll(d);}
                    else if card.is_none(){return target.or(Some(Action::Cancel));}
                } else if let Some(i)=card {
                    let idx=self.page*self.cap+i;
                    if msg==WM_LBUTTONDOWN {
                        if self.moving { self.moving=false; unsafe{let _=KillTimer(self.hwnd,1);} self.draw(); }
                        self.failed=false;
                        self.select(idx);
                        self.drag=Some((i,x,y,false));
                        unsafe{let _=SetCapture(self.hwnd);}
                    } else if !self.moving {self.select(idx);}
                }
            }
            WM_KEYDOWN if self.drag.is_some() && wp!=27=>{}
            WM_KEYDOWN=>{
                if (wp==32 || wp==27 && self.preview) && !self.cards.is_empty() {
                    if lp & (1<<30)==0 {
                        self.hover_space=None;
                        self.moving=false;
                        self.preview=!self.preview;
                        self.draw();
                    }
                    return None;
                }
                if self.hover_space.is_some() && (matches!(wp,113|46) ||
                    matches!(wp,37|39) && unsafe{windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(17)<0}){return self.manage(wp);}
                if matches!(wp,37|39) && self.ids.len()>1 && unsafe{windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(17)<0} {
                    if let Some(i)=self.ids.iter().position(|&id|id==self.current){
                        let next=i.saturating_add_signed(if wp==37 {-1}else{1});
                        return (next!=i && next<self.ids.len()).then_some(Action::Space(next));
                    }
                }
                let n=self.windows.len().max(1) as i32;
                let d=match wp {
                    27=>return Some(Action::Cancel), 13=>return self.pick(self.selected),
                    33=>return Some(Action::Page(-1)),34=>return Some(Action::Page(1)),
                    9 if unsafe{windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(16)<0}=>-1,
                    36=>{self.select(0);return None;},35=>{self.select(n as usize-1);return None;},
                    37=>-1,39|9=>1,38=>-(self.cols as i32),40=>self.cols as i32,_=>0
                };
                self.select((self.selected as i32+d).rem_euclid(n) as usize);
            }
            _=>{}
        }
        None
    }
}
fn with<R>(f:impl FnOnce(&mut View)->R)->Option<R>{
    VIEW.with(|cell|cell.try_borrow_mut().ok()?.as_mut().map(f))
}
fn constrain_size(r:RECT,work:RECT)->(i32,i32){
    let factor=(width(work) as f64/width(r).max(1) as f64).min(height(work) as f64/height(r).max(1) as f64).min(1.);
    ((width(r) as f64*factor).round() as i32,(height(r) as f64*factor).round() as i32)
}
#[test]
fn monitor_transfer_keeps_aspect_and_never_enlarges(){
    let work=rect(-1280,0,1280,980);
    assert_eq!(constrain_size(rect(1024,80,1920,1080),work),(1280,720));
    assert_eq!(constrain_size(rect(100,80,480,600),work),(480,600));
}
fn move_monitor(h:HWND,pid:u32,point:POINT,origin:RECT)->bool {
    let monitor=crate::display::at_point(point).rect;
    if !inside(monitor,point.x,point.y) || monitor==origin || pid==0 || shell::window_pid(h)!=pid {return false;}
    let (work,_)=crate::display::work_at(point);
    unsafe{
        let mut r=RECT::default();
        if IsIconic(h).as_bool() || IsZoomed(h).as_bool() || GetWindowRect(h,&mut r).is_err(){return false;}
        let (w,hgt)=constrain_size(r,work);
        if w<1 || hgt<1 {return false;}
        let left=(point.x-w/2).clamp(work.left,work.right-w);
        let top=(point.y-hgt/2).clamp(work.top,work.bottom-hgt);
        SetWindowPos(h,HWND::default(),left,top,w,hgt,SWP_ASYNCWINDOWPOS|SWP_NOACTIVATE|SWP_NOZORDER).is_ok()
    }
}
pub fn awake()->bool {with(|v|v.moving).unwrap_or(false)}
pub fn frame(){
    let done=with(|v|{
        if !v.moving {return None;}
        v.animate();
        if v.moving {None} else {v.exiting.take()}
    }).flatten();
    if let Some(action)=done {
        let dest=if let Action::Space(i)=action {with(|v|v.ids.get(i).copied()).flatten()}else{None};
        close();
        if let Some(id)=dest {let _=Spaces::read().and_then(|s|s.switch(id));}
        if let Action::Pick(h,pid)=action {
            if pid!=0 && shell::window_pid(h)==pid {crate::push(crate::Ev::OverviewPick(h,pid));}
        }
    }
}
pub fn close(){
    if let Some(v)=VIEW.with(|cell| cell.try_borrow_mut().ok()?.take()){
        let hwnd=v.hwnd;
        drop(v);
        unsafe {let _=DestroyWindow(hwnd);}
    }
}
unsafe extern "system" fn proc(h:HWND,msg:u32,w:WPARAM,l:LPARAM)->LRESULT {
    if matches!(msg,WM_CHAR|WM_CLOSE|WM_DISPLAYCHANGE|WM_DPICHANGED|WM_ACTIVATE|WM_RBUTTONUP|WM_CAPTURECHANGED|WM_CANCELMODE|WM_LBUTTONDOWN|WM_MOUSEWHEEL|WM_MOUSEMOVE|WM_LBUTTONUP|WM_KEYDOWN){
        if let Some(action)=with(|v|v.event(msg,w.0,l.0)).flatten(){
            if matches!(action,Action::Cancel|Action::Pick(..)|Action::Space(_)) && matches!(msg,WM_KEYDOWN|WM_LBUTTONUP)
                && crate::flyout::motion() && with(|v|{
                    if v.drag.is_some() || v.moving || !v.cards.iter().any(|c|c.image.is_some()){return false;}
                    v.exiting=Some(action);
                    v.moving=true;
                    v.draw();
                    true
                })==Some(true){return LRESULT(0);}
            if let Action::Page(n)=action {with(|v|v.page_by(n));return LRESULT(0);}
            let dest=if let Action::Space(i)=action {with(|v|v.ids[i])}else{None};
            close();
            if let Some(id)=dest {let _=Spaces::read().and_then(|s|s.switch(id));}
            match action {
                Action::Pick(win,pid) if pid!=0 && shell::window_pid(win)==pid => crate::push(crate::Ev::OverviewPick(win,pid)),
                Action::Remove(id,base) if id!=base=>{
                    if MessageBoxW(HWND::default(),w!("移除此桌面？其中的窗口将转到当前桌面。"),w!("桌面概览"),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)==IDYES {
                        if let Some(api)=Spaces::read(){api.remove(id,base);}
                    }
                }
                Action::New=>{
                    if let Some(api)=Spaces::read(){
                        if let Some(id)=api.create(){let _=Spaces::read().and_then(|s|s.switch(id));}
                    }else{crate::menubar::key(&[0x5b,0x11,b'D']);}
                }
                Action::Keys(k)=>crate::menubar::key(k),
                _=>{}
            }
        }
        return LRESULT(0);
    }
    DefWindowProcW(h,msg,w,l)
}
pub fn open(){
    if with(|_|()).is_some(){close();return;}
    let mut cursor=POINT::default();
    unsafe {let _=GetCursorPos(&mut cursor);}
    let display=crate::display::at_point(cursor);
    let screen=display.rect;
    let (w,h)=(width(screen),height(screen));
    let s=(display.scale.round() as i32).clamp(1,(w/650).min(h/600).max(1));
    if w<1 || h<1 {return;}
    let Some(surface)=gfx::Surface::new(w as u32,h as u32) else{return};
    let api=Spaces::read();
    let ids=api.as_ref().map(Spaces::ids).unwrap_or_default();
    let current=api.as_ref().map_or(GUID::zeroed(),|s|s.current);
    let first=ids.iter().position(|g|*g==current).unwrap_or(0).saturating_sub(1);
    #[cfg(not(test))]
    let windows=shell::Shell::overview_windows(ids.len()>1);
    #[cfg(test)]
    let windows=TEST_WINS.with(|w|w.take());
    let mut layout=Vec::new();
    let windows=windows.into_iter().filter(|win|{
        let id=api.as_ref().and_then(|s|s.of(win.hwnd)).unwrap_or(current);
        layout.push((id,win.hwnd,win.pid));
        id==current || !ids.contains(&id)
    }).collect();
    let mut wallpaper=gfx::wallpaper_on(Some(screen),(w/4).max(1) as u32,(h/4).max(1) as u32);
    if let Some(img)=&mut wallpaper {gfx::blur(img,2.);}
    unsafe {
        let Ok(inst)=GetModuleHandleW(None) else{return};
        let wc=WNDCLASSW{lpfnWndProc:Some(proc),hInstance:inst.into(),lpszClassName:w!("DockWindowOverview"),
            hCursor:LoadCursorW(None,IDC_ARROW).unwrap_or_default(),..Default::default()};
        RegisterClassW(&wc);
        let Ok(hwnd)=CreateWindowExW(WS_EX_TOPMOST|WS_EX_LAYERED|WS_EX_TOOLWINDOW,w!("DockWindowOverview"),w!("桌面概览"),
            WS_POPUP,screen.left,screen.top,w,h,HWND::default(),HMENU::default(),inst,None) else{return};
        let mut v=View{hwnd,screen,scale:s,surface,wallpaper,windows,cards:vec![],selected:0,page:0,preview:false,cols:1,
            cap:((w/(270*s)).max(1)*((h-160*s)/(190*s)).max(1)).clamp(1,12) as usize,
            began:Instant::now(),moving:crate::flyout::motion(),names:api.as_ref().map(Spaces::names).unwrap_or_default(),hover_space:None,edit:None,exiting:None,controls:vec![],ids,current,first,layout,minis:vec![],drag:None,ghost:None,failed:false};
        v.load();
        // The main DWM-paced frame loop drives entry and exit.
        VIEW.with(|c| *c.borrow_mut()=Some(v));
        let _=ShowWindow(hwnd,SW_SHOW);
        let _=SetForegroundWindow(hwnd);
        let _=SetWindowPos(hwnd,HWND_TOPMOST,0,0,0,0,SWP_NOSIZE|SWP_NOMOVE|SWP_NOACTIVATE);
        let _=windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
    }
}

#[cfg(test)]
thread_local! {static TEST_WINS: std::cell::RefCell<Vec<shell::AppWindow>> = const { std::cell::RefCell::new(Vec::new()) };}
#[cfg(test)]
mod tests{
    #[test]
    #[ignore = "interactive DWM check, temporary windows only"]
    fn overview_live() {
        unsafe {
            let _=windows::Win32::System::Com::CoInitializeEx(None,windows::Win32::System::Com::COINIT_MULTITHREADED);
            let mut handles=vec![];
            let mut surfaces=vec![];
            for i in 0..4 {
                let hwnd=CreateWindowExW(WS_EX_LAYERED|WS_EX_TOOLWINDOW,w!("STATIC"),w!("Overview test"),WS_POPUP,
                    100,120,640,360,HWND::default(),HMENU::default(),GetModuleHandleW(None).unwrap(),None).unwrap();
                let mut sf=gfx::Surface::new(640,360).unwrap();
                sf.pixmap().fill(Color::from_rgba8(180,90+i*25,60,255));
                label(&mut sf.pixmap(),&format!("Preview {}",i+1),320,180,36,500);
                sf.present(hwnd,100+i as i32*120,120+i as i32*90);
                let _=ShowWindow(hwnd,SW_SHOWNOACTIVATE);
                handles.push(hwnd);
                surfaces.push(sf);
            }
            for pass in 0..3 {
                TEST_WINS.with(|wins|*wins.borrow_mut()=handles.iter().enumerate().map(|(i,&hwnd)|shell::AppWindow {
                    hwnd,pid:std::process::id(),title:format!("测试窗口 {}",i+1),exe:None,aumid:None,window_aumid:None,
                    profile_directory:None,relaunch:None
                }).collect());
                open();
                let hwnd=with(|v| {
                    assert_eq!(v.cards.len(),4);
                    assert!(v.cards.iter().all(|c|c.image.is_some()));
                    v.moving=false; v.animate();
                    v.hwnd
                }).unwrap();
                DwmFlush().unwrap();
                SendMessageW(hwnd,WM_KEYDOWN,WPARAM(39),LPARAM(0));
                assert_eq!(with(|v|v.selected),Some(1));
                SendMessageW(hwnd,WM_KEYDOWN,WPARAM(32),LPARAM(0));
                SendMessageW(hwnd,WM_KEYDOWN,WPARAM(32),LPARAM(1<<30));
                assert_eq!(with(|v|v.zoom().is_some()),Some(true));
                SendMessageW(hwnd,WM_KEYDOWN,WPARAM(27),LPARAM(0));
                assert_eq!(with(|v|v.preview),Some(false));
                let p=with(|v|v.cards[1].end).unwrap();
                let at=LPARAM((((p.top+5)<<16)|(p.left+5)) as isize);
                SendMessageW(hwnd,WM_RBUTTONUP,WPARAM(0),at);
                assert_eq!(with(|v|v.preview),Some(true));
                SendMessageW(hwnd,WM_MOUSEWHEEL,WPARAM(120<<16),LPARAM(0));
                assert_eq!(with(|v|v.selected),Some(0));
                SendMessageW(hwnd,WM_RBUTTONUP,WPARAM(0),at);
                assert_eq!(with(|v|v.preview),Some(false));
                if pass==0 {
                    DwmFlush().unwrap();
                    let r=with(|v|v.screen).unwrap();
                    let img=crate::genie::grab(r,940).unwrap();
                    let path=format!(r"{}/target/overview.png",env!("CARGO_MANIFEST_DIR"));
                    assert!(gfx::save_png(&path,img.width(),img.height(),img.data()));
                }
                SendMessageW(hwnd,WM_KEYDOWN,WPARAM(27),LPARAM(0));
                if awake(){
                    with(|v|v.began=Instant::now()-std::time::Duration::from_millis(300));
                    frame();
                }
                assert!(!IsWindow(hwnd).as_bool());
                assert!(with(|_|()).is_none());
            }
            for h in handles { let _=DestroyWindow(h); }
        }
    }
    #[test]
    #[ignore = "creates and removes one private test desktop"]
    fn spaces_drop_live(){
        unsafe {
            let _=windows::Win32::System::Com::CoInitializeEx(None,windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            let s=Spaces::read().unwrap();
            let pid=std::env::var("DOCK_PROBE_PID").unwrap().parse::<u32>().unwrap();
            let h=FindWindowW(None,w!("MacDock isolated desktop probe 19A")).unwrap();
            assert_eq!(shell::window_pid(h),pid);
            assert!(IsWindowVisible(h).as_bool());
            assert_eq!(s.of(h),Some(s.current));
            let dest=s.create().unwrap();
            assert!(!s.ids().contains(&dest));
            struct Cleanup(GUID,GUID);
            impl Drop for Cleanup {
                fn drop(&mut self){close();println!("cleanup {:?} {:?}",self.0,Spaces::cleanup(self.0,self.1));}
            }
            let _guard=Cleanup(dest,s.current);
            let extra=Spaces::read().unwrap();
            assert!(extra.rename(dest,"临时验证"));
            assert_eq!(extra.names().get(&dest).map(String::as_str),Some("临时验证"));
            assert!(extra.reorder(dest,0));
            assert_eq!(Spaces::read().unwrap().ids()[0],dest);
            TEST_WINS.with(|wins|wins.borrow_mut().push(shell::AppWindow{hwnd:h,pid,title:"测试窗口".into(),
                exe:None,aumid:None,window_aumid:None,profile_directory:None,relaunch:None}));
            open();
            let (hwnd,src,dst)=with(|v|{
                v.moving=false;v.draw();
                if !v.controls.iter().any(|(_,a)|matches!(a,Action::Space(i) if v.ids[*i]==dest)){v.scroll(1);}
                let r=v.controls.iter().find(|(_,a)|matches!(a,Action::Space(i) if v.ids[*i]==dest)).unwrap().0;
                (v.hwnd,v.cards[0].end,r)
            }).unwrap();
            let pos=|r:RECT|LPARAM((((r.top+r.bottom)/2)<<16 | ((r.left+r.right)/2)) as isize);
            SendMessageW(hwnd,WM_LBUTTONDOWN,WPARAM(1),pos(src));
            SendMessageW(hwnd,WM_MOUSEMOVE,WPARAM(1),pos(dst));
            assert_eq!(with(|v|v.ghost.is_some()),Some(true));
            SendMessageW(hwnd,WM_LBUTTONUP,WPARAM(0),pos(dst));
            DwmFlush().unwrap();
            assert_eq!(s.of(h),Some(dest));
            assert_eq!(with(|v|v.cards.is_empty() && v.minis.iter().any(|m|m.0==dest && m.2.is_some())),Some(true));
            assert!(shell::Shell::overview_windows(true).iter().any(|w|w.hwnd==h));
            assert_eq!(Spaces::read().unwrap().current,s.current);
            close();
            assert_eq!(shell::window_pid(h),pid);
            SendMessageW(h,WM_CLOSE,WPARAM(0),LPARAM(0));
            for _ in 0..40 {if !IsWindow(h).as_bool(){break;}std::thread::sleep(std::time::Duration::from_millis(25));}
        }
    }
    use super::*;
    #[test]
    #[ignore = "requires two monitors"]
    fn move_probe_to_second_monitor(){
        unsafe {
            let a=crate::display::Display::primary().rect;
            let b=crate::display::secondary()[0].rect;
            let h=CreateWindowExW(WS_EX_TOOLWINDOW,w!("STATIC"),w!("Monitor test"),WS_POPUP,
                a.left+10,a.top+20,400,240,HWND::default(),HMENU::default(),GetModuleHandleW(None).unwrap(),None).unwrap();
            let point=POINT{x:(b.left+b.right)/2,y:(b.top+b.bottom)/2};
            assert!(!move_monitor(h,0,point,a));
            assert!(move_monitor(h,std::process::id(),point,a));
            let mut r=RECT::default();
            GetWindowRect(h,&mut r).unwrap();
            assert!(inside(b,r.left,r.top));
            let mut ghost=DragPreview::new(h,std::process::id()).unwrap();
            let handle=ghost.hwnd;
            ghost.follow(POINT{x:a.left+80,y:a.top+80},r);
            ghost.follow(point,r);
            let mut preview=RECT::default();
            GetWindowRect(handle,&mut preview).unwrap();
            assert!(inside(b,preview.left,preview.top));
            drop(ghost);
            assert!(!IsWindow(handle).as_bool());
            let _=DestroyWindow(h);
        }
    }
    #[test]
    fn overview_cards_fit_monitors(){
        for (w,h,u) in [(1920,1080,1),(1600,2560,2),(1280,720,1),(3840,2160,2)]{
            for n in 1..=12 {
                let (_,cards)=grid(w,h,n,u);
                for (i,&cell) in cards.iter().enumerate(){
                    let r=fit(cell,1920,1080);
                    assert!(r.left>=0 && r.top>=0 && r.right<=w && r.bottom<=h);
                    for b in &cards[..i] {assert!(cell.left>=b.right||cell.right<=b.left||cell.top>=b.bottom||cell.bottom<=b.top);}
                }
            }
        }
    }
}
