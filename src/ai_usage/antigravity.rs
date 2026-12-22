//! Read only Antigravity's local per-step usage metadata. Never read step_payload.
//! Wire layout cross-checked against github.com/nocoo/pew/blob/main/docs/51-antigravity-support.md
use super::*;
use std::ffi::{c_void,c_char,CString};

#[derive(Clone,Copy,Default,Debug)]
struct Call { time:i64, input:u64, output:u64, cache:u64, id:u64 }
#[derive(Default,Clone,Debug)]
pub(crate) struct Stats {
    pub calls:u64, pub input:u64, pub output:u64, pub cache:u64, pub incomplete:bool,
}
type Stamp = [(SystemTime,u64);2];
#[derive(Default)]
pub(super) struct Reader {
    files: HashMap<PathBuf,(Stamp,Vec<Call>)>,
}
fn take<'a>(src:&mut &'a [u8],n:usize)->Option<&'a [u8]>{
    let (head,tail)=src.split_at_checked(n)?;
    *src=tail;
    Some(head)
}
fn num(src:&mut &[u8])->Option<u64>{
    let mut val=0;
    for shift in (0..64).step_by(7) {
        let b=take(src,1)?[0];
        if shift==63 && b>1 {return None;}
        val|=((b&127) as u64)<<shift;
        if b<128 {return Some(val);}
    }
    None
}
fn fields(mut src:&[u8],mut f:impl FnMut(u64,u64,&[u8]))->Option<()>{
    while !src.is_empty(){
        let k=num(&mut src)?;
        if k<8 {return None;}
        match k&7 {
            0=>f(k>>3,num(&mut src)?,&[]),
            1=>{take(&mut src,8)?;},
            2=>{let n=usize::try_from(num(&mut src)?).ok()?;f(k>>3,0,take(&mut src,n)?);},
            5=>{take(&mut src,4)?;},
            _=>return None,
        }
    }
    Some(())
}
fn decode(src:&[u8])->Option<Option<Call>> {
    use std::hash::{Hash,Hasher};
    let mut c=Call::default();
    let (mut has,mut ok,mut reasoning,mut visible)=(false,true,0u64,0u64);
    fields(src,|k,_,v|match k{
        1=>ok &= fields(v,|tag,n,_|if tag==1 { c.time=n as i64 }).is_some(),
        9=>{
            has=true;
            ok &= fields(v,|tag,n,b|match tag {
                2|4=>c.input=c.input.saturating_add(n),
                3=>c.output=n,5=>c.cache=n,9=>reasoning=n,10=>visible=n,
                11 if !b.is_empty()=>{ let mut h=std::collections::hash_map::DefaultHasher::new(); b.hash(&mut h); c.id=h.finish(); },
                _=>{}
            }).is_some();
        },
        _=>{}
    })?;
    if !has {return Some(None);}
    if !ok || c.time<=0 || c.input>100_000_000 || c.output>100_000_000 || c.cache>100_000_000 ||
       ((reasoning!=0||visible!=0) && reasoning.checked_add(visible)?!=c.output) {return None;}
    Some((c.input+c.output+c.cache>0).then_some(c))
}

type Ptr=*mut c_void;
fn read(path:&Path,cut:i64)->Option<Vec<Call>> {
    let path=CString::new(path.to_str()?).ok()?;
    let (mut db,mut st)=(std::ptr::null_mut(),std::ptr::null_mut());
    unsafe {
        use windows::core::{s,w};
        use windows::Win32::System::LibraryLoader::{GetProcAddress,LoadLibraryExW,LOAD_LIBRARY_SEARCH_SYSTEM32};
        static LIB:OnceLock<isize>=OnceLock::new();
        let lib=windows::Win32::Foundation::HMODULE(*LIB.get_or_init(||
            LoadLibraryExW(w!("winsqlite3.dll"),None,LOAD_LIBRARY_SEARCH_SYSTEM32).map_or(0,|m|m.0 as isize)) as _);
        if lib.is_invalid(){return None;}
        let sqlite3_open_v2:unsafe extern "C" fn(path:*const c_char,db:*mut Ptr,flags:i32,vfs:*const c_char)->i32 = std::mem::transmute(GetProcAddress(lib,s!("sqlite3_open_v2"))?);
        let sqlite3_close:unsafe extern "C" fn(db:Ptr)->i32 = std::mem::transmute(GetProcAddress(lib,s!("sqlite3_close"))?);
        let sqlite3_prepare_v2:unsafe extern "C" fn(db:Ptr,sql:*const c_char,len:i32,stmt:*mut Ptr,tail:*mut *const c_char)->i32 = std::mem::transmute(GetProcAddress(lib,s!("sqlite3_prepare_v2"))?);
        let sqlite3_step:unsafe extern "C" fn(stmt:Ptr)->i32 = std::mem::transmute(GetProcAddress(lib,s!("sqlite3_step"))?);
        let sqlite3_column_blob:unsafe extern "C" fn(stmt:Ptr,col:i32)->*const u8 = std::mem::transmute(GetProcAddress(lib,s!("sqlite3_column_blob"))?);
        let sqlite3_column_bytes:unsafe extern "C" fn(stmt:Ptr,col:i32)->i32 = std::mem::transmute(GetProcAddress(lib,s!("sqlite3_column_bytes"))?);
        let sqlite3_finalize:unsafe extern "C" fn(stmt:Ptr)->i32 = std::mem::transmute(GetProcAddress(lib,s!("sqlite3_finalize"))?);
        let result=(||{
            if sqlite3_open_v2(path.as_ptr(),&mut db,1,std::ptr::null())!=0 {return None;}
            let sql=c"SELECT metadata FROM steps WHERE metadata IS NOT NULL ORDER BY idx DESC";
            if sqlite3_prepare_v2(db,sql.as_ptr(),-1,&mut st,std::ptr::null_mut())!=0 {return None;}
            let mut out=Vec::new();
            loop {
                match sqlite3_step(st){
                    100=>{
                        let n=sqlite3_column_bytes(st,0);
                        if n==0 {continue;}
                        if !(1..=1048576).contains(&n){return None;}
                        let ptr=sqlite3_column_blob(st,0);
                        if ptr.is_null(){return None;}
                        if let Some(c)=decode(std::slice::from_raw_parts(ptr,n as usize))? {
                            if c.time>=cut {out.push(c);}
                        }
                    },
                    101=>return Some(out),
                    _=>return None,
                }
            }
        })();
        if !st.is_null(){sqlite3_finalize(st);}
        if !db.is_null(){sqlite3_close(db);}
        result
    }
}
fn stamp(p:&Path)->(SystemTime,u64) {
    std::fs::metadata(p).ok().map(|m|(m.modified().unwrap_or(UNIX_EPOCH),m.len())).unwrap_or((UNIX_EPOCH,0))
}
impl Reader {
    pub(super) fn update(&mut self,home:&Path,s:&mut Summary,off:i64) {
        let now=s.now;
        let cut=now-KEEP_SECS;
        let day=(now+off).div_euclid(86400)*86400-off;
        let mut stats=Stats::default();
        let mut live=HashSet::new();
        let mut installed=false;
        for app in ["antigravity","antigravity-cli"] {
            let dir=home.join(".gemini").join(app).join("conversations");
            let Ok(entries)=std::fs::read_dir(&dir) else {continue};
            installed=true;
            for entry in entries.flatten() {
                let p=entry.path();
                if p.extension().is_none_or(|e|e!="db") {continue;}
                let sig=[stamp(&p),stamp(&p.with_extension("db-wal"))];
                if sig.iter().all(|v|v.0<UNIX_EPOCH+Duration::from_secs(cut as u64)){continue;}
                live.insert(p.clone());
                if self.files.get(&p).is_some_and(|v|v.0==sig){continue;}
                if let Some(rows)=read(&p,cut) {self.files.insert(p,(sig,rows));}
                else {stats.incomplete=true;} // keep last good snapshot and retry next pass
            }
        }
        self.files.retain(|p,_| live.contains(p));
        if !installed{return;}
        let mut seen=HashSet::new();
        let mut events=Vec::new();
        for (path,(_,rows)) in &self.files {
            let mut session=Session{provider:"Antigravity", title:format!("Antigravity · {}",path.file_stem().unwrap_or_default().to_string_lossy().chars().take(6).collect::<String>()),..Default::default()};
            for c in rows {
                if c.time<cut || c.time>now || (c.id!=0&&!seen.insert(c.id)){continue;}
                let total=c.input+c.output;
                events.push((c.time,total));
                session.last=session.last.max(c.time);
                session.total+=total;
                if c.time>=now-1800 {session.tok30+=total;}
                if c.time>=now-300 {session.tok5+=total;}
                if c.time>=day {
                    stats.calls+=1; stats.input+=c.input; stats.output+=c.output; stats.cache+=c.cache;
                }
            }
            if session.tok30!=0 {s.sessions.push(session);}
        }
        events.sort_unstable_by_key(|v|v.0);
        s.antigravity=Some(provider("Antigravity",&events,now,off));
        s.ag_stats=stats;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usage_fields_do_not_double_count_reasoning_or_cache() {
        let mut bytes=vec![10,2,8,12,74,12,16,10,24,8,32,3,40,50,72,6,80,2];
        let c=decode(&bytes).unwrap().unwrap();
        assert_eq!((c.time,c.input,c.output,c.cache),(12,13,8,50));
        bytes[17]=4; assert!(decode(&bytes).is_none());
        bytes.pop(); assert!(decode(&bytes).is_none());
        assert!(decode(&[255;10]).is_none());
    }
    #[test]
    #[ignore="read local usage metadata only"]
    fn antigravity_live(){
        let mut reader=Reader::default();
        let mut s=Summary{now:now(),..Default::default()};
        let home=PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        reader.update(&home,&mut s,utc_offset());
        let p=s.antigravity.as_ref().unwrap();
        println!("today {} {:?}, loaded {} databases",p.today,s.ag_stats,reader.files.len());
        assert_eq!(p.today,s.ag_stats.input+s.ag_stats.output);
        let total=p.today;
        let mut again=Summary{now:s.now,..Default::default()};
        reader.update(&home,&mut again,utc_offset());
        assert_eq!(again.antigravity.unwrap().today,total);
    }
}
