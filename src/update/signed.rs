//! Preserve Authenticode bytes and let Windows evaluate the script as a file.
//! No alternate execution path if the signed file is rejected.
use std::{fs::{self, File, OpenOptions}, io::{self, Read, Write},
          os::windows::fs::OpenOptionsExt, path::PathBuf};

pub(super) struct Script {
    pub(super) path: PathBuf,
    lock: Option<File>,
}
impl Script {
    pub(super) fn stage(bytes: &[u8]) -> io::Result<Self> {
        let id = windows::core::GUID::new().map_err(io::Error::other)?;
        let path = std::env::temp_dir().join(format!("MacDock-Update-{id:?}.ps1"));
        let mut out=OpenOptions::new().create_new(true).write(true).share_mode(0).open(&path)?;
        let mut script=Self {path,lock:None};
        let result=out.write_all(bytes);
        drop(out);
        result?;
        // Deny writes/deletion while PowerShell opens and reads the file.
        let mut lock=OpenOptions::new().read(true).share_mode(1).open(&script.path)?;
        let mut actual=Vec::new();
        (&mut lock).take(bytes.len() as u64+1).read_to_end(&mut actual)?;
        if actual!=bytes {return Err(io::ErrorKind::InvalidData.into());}
        script.lock=Some(lock);
        Ok(script)
    }
}
impl Drop for Script {
    fn drop(&mut self) {
        drop(self.lock.take());
        let _=fs::remove_file(&self.path);
    }
}
#[test]
fn staged_bytes_are_locked_and_removed(){
    let bytes=b"\xef\xbb\xbf# offline fixture\r\n";
    let s=Script::stage(bytes).unwrap();
    assert_eq!(fs::read(&s.path).unwrap(),bytes);
    assert!(OpenOptions::new().write(true).open(&s.path).is_err());
    let path=s.path.clone();
    drop(s);
    assert!(!path.exists());
}
