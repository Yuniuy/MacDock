//! Windows 11 virtual desktops. Bind the exact shell interface IDs only. Do
//! not guess method offsets on unknown versions. Objects live for one call.
use windows::core::{interface,GUID,Interface,IUnknown,IUnknown_Vtbl,HRESULT};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance,IServiceProvider,CLSCTX_LOCAL_SERVER,CLSCTX_ALL};
use windows::Win32::UI::Shell::{IVirtualDesktopManager,VirtualDesktopManager};
use std::ffi::c_void;

#[interface("3F07F4BE-B107-441A-AF0F-39D82529072C")]
unsafe trait Desk: IUnknown {
    fn visible(&self,view:*mut c_void,yes:*mut i32)->HRESULT;
    fn get_id(&self,out:*mut GUID)->HRESULT;
    fn name(&self,out:*mut windows::core::HSTRING)->HRESULT;
}
#[interface("92CA9DCD-5622-4BBA-A805-5E9F541BD8C9")]
unsafe trait List: IUnknown {
    fn count(&self,n:*mut u32)->HRESULT;
    fn get(&self,n:u32,iid:*const GUID,out:*mut *mut c_void)->HRESULT;
}
#[interface("1841C6D7-4F9D-42C0-AF41-8747538F10E5")]
unsafe trait Views: IUnknown {
    fn all(&self,out:*mut *mut c_void)->HRESULT;
    fn ordered(&self,out:*mut *mut c_void)->HRESULT;
    fn by_app(&self,id:*const u16,out:*mut *mut c_void)->HRESULT;
    fn by_hwnd(&self,h:HWND,out:*mut *mut c_void)->HRESULT;
}
#[interface("53F5CA0B-158F-4124-900C-057158060B27")]
unsafe trait Manager: IUnknown {
    fn count(&self,n:*mut u32)->HRESULT;
    fn transfer(&self,view:*mut c_void,desk:*mut c_void)->HRESULT;
    fn movable(&self,view:*mut c_void,yes:*mut i32)->HRESULT;
    fn current(&self,out:*mut *mut c_void)->HRESULT;
    fn desktops(&self,out:*mut *mut c_void)->HRESULT;
    fn adjacent(&self,desk:*mut c_void,dir:i32,out:*mut *mut c_void)->HRESULT;
    fn switch(&self,desk:*mut c_void)->HRESULT;
    // 26100+ inserted one method before CreateDesktop, retaining the IID.
    fn reserved_switch(&self,d:*mut c_void)->HRESULT;
    fn create(&self,out:*mut *mut c_void)->HRESULT;
    fn reorder(&self,desk:*mut c_void,index:i32)->HRESULT;
    fn remove(&self,desk:*mut c_void,fallback:*mut c_void)->HRESULT;
    fn find_id(&self,g:*const GUID,out:*mut *mut c_void)->HRESULT;
    fn included(&self,d:*mut c_void,a:*mut *mut c_void,b:*mut *mut c_void)->HRESULT;
    fn rename(&self,d:*mut c_void,name:*mut c_void)->HRESULT;
}
unsafe fn take<T:Interface>(f:impl FnOnce(*mut *mut c_void)->HRESULT)->Option<T>{
    let mut ptr=std::ptr::null_mut();
    f(&mut ptr).ok().ok()?;
    (!ptr.is_null()).then(||T::from_raw(ptr))
}
fn id(d:&Desk)->Option<GUID>{
    let mut g=GUID::zeroed();
    unsafe{d.get_id(&mut g).ok().ok()?;}
    (g!=GUID::zeroed()).then_some(g)
}
pub struct Spaces {
    provider:IServiceProvider, api:Manager, public:IVirtualDesktopManager,
    desktops:Vec<(GUID,Desk)>, pub current:GUID,
}
impl Spaces {
    #[cfg(test)]
    pub fn cleanup(new:GUID,base:GUID)->bool{
        use windows::Win32::{UI::WindowsAndMessaging::*,Foundation::{BOOL,LPARAM}};
        unsafe extern "system" fn collect(h:HWND,l:LPARAM)->BOOL {
            if IsWindowVisible(h).as_bool(){(*(l.0 as *mut Vec<HWND>)).push(h);}
            true.into()
        }
        let Some(api)=Self::read() else{return false};
        if api.current!=base || new==base{return false;}
        let (Some(d),Some(orig))=(api.find(new),api.find(base)) else{return false};
        let mut wins=Vec::<HWND>::new();
        unsafe{
            if EnumWindows(Some(collect),LPARAM(&mut wins as *mut _ as isize)).is_err() ||
                wins.iter().any(|&h|api.of(h)==Some(new)){return false;}
            api.api.remove(d.as_raw(),orig.as_raw()).is_ok()
        }
    }
    pub fn read()->Option<Self>{
        unsafe{
            #[link(name="ntdll")]
            extern "system" {fn RtlGetVersion(info:*mut windows::Win32::System::SystemInformation::OSVERSIONINFOW)->i32;}
            let mut info=windows::Win32::System::SystemInformation::OSVERSIONINFOW::default();
            info.dwOSVersionInfoSize=std::mem::size_of_val(&info) as u32;
            if RtlGetVersion(&mut info)!=0 || !(26100..27000).contains(&info.dwBuildNumber){return None;}
            let shell=GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
            let service=GUID::from_u128(0xc5e0cdca_7b6e_41b2_9fc4_d93975cc467b);
            let provider:IServiceProvider=CoCreateInstance(&shell,None,CLSCTX_LOCAL_SERVER).ok()?;
            let api:Manager=provider.QueryService(&service).ok()?;
            let public=CoCreateInstance(&VirtualDesktopManager,None,CLSCTX_ALL).ok()?;
            let current=id(&take::<Desk>(|p|api.current(p))?)?;
            let list:List=take(|p|api.desktops(p))?;
            let mut n=0;
            list.count(&mut n).ok().ok()?;
            if !(1..=256).contains(&n){return None;}
            let mut desktops=Vec::new();
            for i in 0..n {
                let d:Desk=take(|p|list.get(i,&Desk::IID,p))?;
                desktops.push((id(&d)?,d));
            }
            desktops.iter().any(|v|v.0==current).then_some(Self{provider,api,public,desktops,current})
        }
    }
    pub fn ids(&self)->Vec<GUID>{self.desktops.iter().map(|v|v.0).collect()}
    fn find(&self,g:GUID)->Option<&Desk>{self.desktops.iter().find(|v|v.0==g).map(|v|&v.1)}
    pub fn of(&self,h:HWND)->Option<GUID>{unsafe{
        self.public.GetWindowDesktopId(h).ok()
    }}
    pub fn names(&self)->std::collections::HashMap<GUID,String>{
        self.desktops.iter().filter_map(|(id,d)|{
            let mut s=windows::core::HSTRING::new();
            unsafe{d.name(&mut s).ok().ok()?;}
            (!s.is_empty()).then(||(*id,s.to_string_lossy()))
        }).collect()
    }
    pub fn rename(&self,id:GUID,name:&str)->bool{
        let Some(d)=self.find(id) else{return false};
        let s=windows::core::HSTRING::from(name);
        unsafe{self.api.rename(d.as_raw(),std::mem::transmute_copy(&s)).is_ok()}
    }
    pub fn reorder(&self,id:GUID,index:usize)->bool{
        index<self.desktops.len() && self.find(id).is_some_and(|d|unsafe{self.api.reorder(d.as_raw(),index as i32).is_ok()})
    }
    pub fn remove(&self,id:GUID,base:GUID)->bool{
        if base!=self.current || id==base{return false;}
        let (Some(d),Some(f))=(self.find(id),self.find(base)) else{return false};
        unsafe{self.api.remove(d.as_raw(),f.as_raw()).is_ok()}
    }
    pub fn switch(&self,g:GUID)->Option<()> {
        if g==self.current{return Some(());}
        unsafe{ self.api.switch(self.find(g)?.as_raw()).ok().ok() }
    }
    pub fn create(&self)->Option<GUID>{
        unsafe{id(&take::<Desk>(|p|self.api.create(p))?)}
    }
    pub fn move_to(&self,h:HWND,pid:u32,target:GUID)->bool {
        if pid==0 || crate::shell::window_pid(h)!=pid || self.of(h)!=Some(self.current) {return false;}
        let Some(dest)=self.find(target) else{return false};
        unsafe {
            if self.public.MoveWindowToDesktop(h,&target).is_ok() {return true;}
            let Ok(views)=self.provider.QueryService::<Views>(&Views::IID) else{return false};
            let Some(v)=take::<IUnknown>(|p|views.by_hwnd(h,p)) else{return false};
            let mut yes=0;
            self.api.movable(v.as_raw(),&mut yes).is_ok() && yes!=0 &&
                crate::shell::window_pid(h)==pid && self.api.transfer(v.as_raw(),dest.as_raw()).is_ok()
        }
    }
}
#[test]
#[ignore]
fn spaces_read(){
    unsafe{let _=windows::Win32::System::Com::CoInitializeEx(None,windows::Win32::System::Com::COINIT_APARTMENTTHREADED);}
    let s=Spaces::read().expect("desktop service");
    println!("desktop count {}",s.ids().len());
    assert!(s.ids().contains(&s.current));
}
