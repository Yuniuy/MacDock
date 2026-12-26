//! Local only. Offer once, inline in Control Center, never open a browser unprompted.
use std::{cell::RefCell,time::Instant,path::PathBuf};
struct Usage{starts:u64,seconds:u64,shown:bool,last:Instant}
thread_local!{static STATE:RefCell<Option<Usage>>=const{RefCell::new(None)};}
fn path()->PathBuf{PathBuf::from(crate::config::dir()).join("support-v1.json")}
impl Usage{
 fn due(&self)->bool{!self.shown && (self.starts>=5||self.seconds>=72*3600)}
 fn save(&self)->bool{
    let tmp=path().with_extension("tmp");
    std::fs::write(&tmp,serde_json::json!([self.starts,self.seconds,self.shown]).to_string()).and_then(|_|std::fs::rename(tmp,path())).is_ok()
 }
}
pub fn start(){
 let (starts,seconds,shown)=std::fs::read(path()).ok().and_then(|v|serde_json::from_slice::<(u64,u64,bool)>(&v).ok()).unwrap_or_default();
 let u=Usage{starts:starts.saturating_add(1),seconds,shown,last:Instant::now()};
 if !shown{u.save();}
 STATE.with(|s|*s.borrow_mut()=Some(u));
}
pub fn tick(){
 STATE.with(|s|{if let Some(u)=s.borrow_mut().as_mut(){
    if u.shown||u.due(){return;}
    let dt=u.last.elapsed().as_secs();
    if dt>=60{u.last=Instant::now();u.seconds+=dt.min(65);u.save();}
 }});
}
pub fn offer()->bool{
 STATE.with(|s|s.borrow_mut().as_mut().is_some_and(|u|{
    if !u.due(){return false;}
    u.shown=true;
    u.save()
 }))
}
pub fn open(){
 STATE.with(|s|{if let Some(u)=s.borrow_mut().as_mut(){u.shown=true;u.save();}});
 crate::shell::launch("https://github.com/Yuniuy/MacDock");
}
#[test]
fn once_only(){
 let mut u=Usage{starts:4,seconds:259199,shown:false,last:Instant::now()};
 assert!(!u.due());u.starts+=1;assert!(u.due());u.starts=1;u.seconds+=1;assert!(u.due());u.shown=true;assert!(!u.due());
}
