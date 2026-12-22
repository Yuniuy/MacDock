//! Read-only snapshot of CloudMusic's local favourite list. No account tokens or network.
use super::{Media,Instant,OnceLock};
use std::ffi::{CString,c_char,c_void};
use std::path::Path;
use std::time::SystemTime;

type Ptr=*mut c_void;

// Return one bounded JSON value. No busy wait, and never hold a reader between polls.
fn scalar(path:&Path,sql:&str)->Option<String>{
    use windows::core::{s,w};
    use windows::Win32::System::LibraryLoader::{GetProcAddress,LoadLibraryExW,LOAD_LIBRARY_SEARCH_SYSTEM32};
    static LIB:OnceLock<isize>=OnceLock::new();
    let file=CString::new(path.to_str()?).ok()?;
    let query=CString::new(sql).ok()?;
    unsafe{
        let lib=windows::Win32::Foundation::HMODULE(*LIB.get_or_init(||
            LoadLibraryExW(w!("winsqlite3.dll"),None,LOAD_LIBRARY_SEARCH_SYSTEM32).map_or(0,|m|m.0 as isize)) as _);
        if lib.is_invalid(){return None;}
        macro_rules! api { ($n:literal,$t:ty)=>{std::mem::transmute::<_, $t>(GetProcAddress(lib,s!($n))?)} }
        let open=api!("sqlite3_open_v2",unsafe extern "C" fn(*const c_char,*mut Ptr,i32,*const c_char)->i32);
        let close=api!("sqlite3_close",unsafe extern "C" fn(Ptr)->i32);
        let prepare=api!("sqlite3_prepare_v2",unsafe extern "C" fn(Ptr,*const c_char,i32,*mut Ptr,*mut *const c_char)->i32);
        let finalize=api!("sqlite3_finalize",unsafe extern "C" fn(Ptr)->i32);
        let step=api!("sqlite3_step",unsafe extern "C" fn(Ptr)->i32);
        let text=api!("sqlite3_column_text",unsafe extern "C" fn(Ptr,i32)->*const u8);
        let bytes=api!("sqlite3_column_bytes",unsafe extern "C" fn(Ptr,i32)->i32);
        let (mut db,mut st)=(std::ptr::null_mut(),std::ptr::null_mut());
        let result=(||{
            if open(file.as_ptr(),&mut db,1,std::ptr::null())!=0 ||
               prepare(db,query.as_ptr(),-1,&mut st,std::ptr::null_mut())!=0 || step(st)!=100 {return None}
            let data=text(st,0);
            let n=bytes(st,0);
            if data.is_null() || !(1..=65536).contains(&n){return None}
            std::str::from_utf8(std::slice::from_raw_parts(data,n as usize)).ok().map(str::to_owned)
        })();
        if !st.is_null(){finalize(st);}
        if !db.is_null(){close(db);}
        result
    }
}

fn artist_key(name:&str)->String {
    name.chars().filter(|c|!c.is_whitespace() && !"/、,，&;；".contains(*c)).collect::<String>().to_lowercase()
}

fn resolve(path:&Path,title:&str,artist:&str)->Option<u64> {
    if title.is_empty() || title.len()>1024 || artist.is_empty(){return None}
    let title=title.replace('\'',"''");
    let artist=artist_key(artist);
    // History may trail playback. Only fall back to the track catalogue for a unique match.
    for table in ["historyTracks","dbTrack"] {
        let q=format!("SELECT json_group_array(json_array(id,
            (SELECT group_concat(json_extract(value,'$.name'),'/') FROM json_each(t.jsonStr,'$.artists'))))
            FROM {table} t WHERE json_extract(t.jsonStr,'$.name')='{title}' COLLATE NOCASE");
        let candidates:Vec<(String,Option<String>)>=serde_json::from_str(&scalar(path,&q)?).ok()?;
        let mut ids=candidates.iter().filter(|(_,a)|a.as_ref().is_some_and(|a|artist_key(a)==artist));
        if let Some((id,_))=ids.next(){
            return if ids.next().is_none(){id.parse().ok()}else{None}
        }
    }
    None
}

fn membership(path:&Path,id:u64)->Option<bool>{
    // specialType 5 identifies "liked music". Validate its owner and use the current
    // ID list instead of the cached playlist page, whose track count can lag.
    let q=format!("WITH own AS (
        SELECT e.key AS pid FROM persistentModel m,json_each(m.jsonStr,'$.data.entities') e
        WHERE m.uniKey='page:playlist' AND json_extract(e.value,'$.specialType')=5
        AND CAST(json_extract(e.value,'$.userId') AS TEXT)=(SELECT uid FROM playingCount ORDER BY updateTime DESC LIMIT 1)
    )
    SELECT EXISTS(SELECT 1 FROM json_each(p.jsonStr,'$.trackIds') t
                  WHERE CAST(json_extract(t.value,'$.id') AS INTEGER)={id})
    FROM playlistTrackIds p WHERE p.id=(SELECT pid FROM own) AND (SELECT count(*) FROM own)=1
    AND json_type(p.jsonStr,'$.trackIds')='array'");
    match scalar(path,&q)?.as_str() {"1"=>Some(true),"0"=>Some(false),_=>None}
}

#[derive(Default)]
pub(super) struct Reader {
    key:Option<(String,String)>,
    id:Option<u64>,
    stamp:Option<SystemTime>,
    checked:Option<Instant>,
    value:Option<bool>,
}

impl Reader {
    pub(super) fn lookup(&mut self,m:&Media)->Option<bool>{
        if !super::netease(&m.source){*self=Self::default();return None}
        if !self.key.as_ref().is_some_and(|(t,a)|*t==m.title && *a==m.artist){
            *self=Self{key:Some((m.title.clone(),m.artist.clone())),..Self::default()};
        }
        let path=std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("NetEase/CloudMusic/Library/webdb.dat");
        let stamp=path.metadata().ok()?.modified().ok()?;
        if self.stamp==Some(stamp) && self.checked.is_some_and(|t|t.elapsed().as_secs()<10) {
            return self.value
        }
        let id=match self.id {Some(id)=>id,None=>resolve(&path,&m.title,&m.artist)?};
        self.id=Some(id);
        let value=membership(&path,id)?;
        self.value=Some(value);
        self.checked=Some(Instant::now());
        self.stamp=Some(stamp);
        self.value
    }
}

#[test]
#[ignore="Read-only CloudMusic snapshot"]
fn likes_live() {
    super::com();
    let mut r=Reader::default();
    let mut m=super::test_song().unwrap();
    let t=Instant::now();
    let liked=r.lookup(&m);
    println!("Current membership {liked:?}, query {:?}",t.elapsed());
    assert!(liked.is_some());
    assert_eq!(r.lookup(&m),liked);
    m.title="__missing_song_for_test__".into();
    assert_eq!(r.lookup(&m),None);
    assert!(r.id.is_none());

    // Replay recent distinct songs through the same reader without changing playback.
    let path=std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("NetEase/CloudMusic/Library/webdb.dat");
    let data=scalar(&path,"SELECT json_group_array(json_array(id,json_extract(jsonStr,'$.name'),
        (SELECT group_concat(json_extract(value,'$.name'),'/') FROM json_each(t.jsonStr,'$.artists'))))
        FROM (SELECT * FROM historyTracks ORDER BY playtime DESC LIMIT 24) t").unwrap();
    let recent:Vec<(String,String,String)>=serde_json::from_str(&data).unwrap();
    let mut states=[false;2];
    let mut hits=0;
    for (id,title,artist) in recent {
        m.title=title;
        m.artist=artist;
        let expected=membership(&path,id.parse().unwrap()).unwrap();
        if let Some(actual)=r.lookup(&m){
            assert_eq!(actual,expected);
            states[actual as usize]=true;
            hits+=1;
        }
    }
    println!("Replayed {hits} matches, unliked/liked observed: {states:?}");
    assert!(hits>0);
}
