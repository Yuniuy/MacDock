// Native player selection. No window titles, browser tabs or account data.
use std::sync::Mutex;
use std::time::{Instant,Duration};
use windows::Media::{MediaPlaybackType,Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
}};

#[derive(Default)]
struct Choice {
    preferred: Option<String>,
    last: String,
    available: Vec<(String,bool)>,
}
static CHOICE: std::sync::LazyLock<Mutex<Choice>>=std::sync::LazyLock::new(Default::default);
static MANAGER:Mutex<Option<Manager>>=Mutex::new(None);

// WinRT objects may stop answering during player shutdown. Never wait on the UI thread.
pub(crate) fn wait<T:windows::core::RuntimeType+'static>(op:windows::Foundation::IAsyncOperation<T>,ms:u64)->Option<T>{
    use windows::Foundation::AsyncStatus;
    let start=Instant::now();
    while op.Status().ok()?==AsyncStatus::Started {
        if start.elapsed()>=Duration::from_millis(ms) {let _=op.Cancel();return None}
        std::thread::sleep(Duration::from_millis(6));
    }
    op.GetResults().ok()
}

fn manager()->Option<Manager>{
    if let Some(m)=MANAGER.lock().ok()?.clone(){return Some(m)}
    let m=wait(Manager::RequestAsync().ok()?,1200)?;
    *MANAGER.lock().ok()?=Some(m.clone());
    Some(m)
}

fn browser(id:&str)->bool {
    let lower=id.to_ascii_lowercase();
    let s=lower.rsplit(['\\','/']).next().unwrap_or("");
    s.is_empty() || ["chrome","chromium","msedge","microsoftedge","firefox","mozilla","brave","opera","vivaldi",
        "browser","webview","waterfox","librewolf","qqbrowser","duckduckgo","zen.exe","arc.exe","360se","360chrome"]
        .iter().any(|k|s.contains(k))
}

pub(crate) fn known(id:&str)->bool {
    let lower=id.to_ascii_lowercase();
    let s=lower.rsplit(['\\','/']).next().unwrap_or("");
    let name=s.strip_suffix(".exe").unwrap_or(s);
    matches!(name,"cloudmusic"|"netease.cloudmusic"|"qqmusic"|"tencent.qqmusic"|"kugou"|"kugoumusic"|"kuwomusic"|"kwmusic"|
        "spotify"|"applemusic"|"itunes"|"foobar2000"|"musicbee"|"aimp"|"aimp64"|"yesplaymusic"|"lx-music-desktop"|
        "tidal"|"sodamusic"|"qishui"|"qishui_music"|"listen1"|"汽水音乐"|"网易云音乐"|"酷狗音乐"|"酷我音乐"|"qq音乐")
        || ["spotifyab.spotifymusic_","appleinc.applemusic_","netease.cloudmusic_","netease.163music_",
        "tencent.qqmusic_","microsoft.zunemusic_","cloudmusic!","kugou.kugoumusic_","bytedance.sodamusic_"]
        .iter().any(|k|s.starts_with(k))
}

fn label(id:&str)->String {
    let leaf=id.rsplit(['\\','/']).next().unwrap_or("");
    let n=leaf.to_ascii_lowercase();
    if crate::widget_data::netease(id){return crate::i18n::t("NetEase Cloud Music").into()}
    for (key,name) in [("qqmusic",crate::i18n::t("QQ Music")),("kugou",crate::i18n::t("Kugou Music")),("kuwo",crate::i18n::t("Kuwo Music")),("kwmusic",crate::i18n::t("Kuwo Music")),
        ("qishui",crate::i18n::t("Soda Music")),("sodamusic",crate::i18n::t("Soda Music")),("spotify","Spotify"),("applemusic","Apple Music"),
        ("zunemusic",crate::i18n::t("Windows Media Player"))] {
        if n.contains(key){return name.into()}
    }
    leaf.trim_end_matches(".exe").chars().filter(|c|!c.is_control()).take(40).collect()
}

fn score(id:&str,music:bool,playing:bool,choice:&Choice,bound:Option<&str>)->Option<u8>{
    if browser(id) || bound.is_some_and(|s|s!=id){return None}
    let preferred=choice.preferred.as_deref()==Some(id);
    if !music && !preferred && bound.is_none(){return None}
    Some(8*preferred as u8 + 4*playing as u8 + 2*(choice.last==id) as u8 + known(id) as u8)
}

fn ranked(bound:Option<&str>)->Option<Vec<Session>>{
    let m=manager()?;
    let Ok(list)=m.GetSessions() else{*MANAGER.lock().ok()?=None;return None};
    let mut candidates=Vec::new();
    for index in 0..list.Size().ok()?.min(128) {
        let Ok(s)=list.GetAt(index) else{continue};
        let Ok(id)=s.SourceAppUserModelId() else{continue};
        let id=id.to_string();
        if browser(&id)||bound.is_some_and(|b|b!=id){continue}
        let Ok(info)=s.GetPlaybackInfo() else{continue};
        let Ok(status)=info.PlaybackStatus() else{continue};
        if status==Status::Closed {continue}
        let kind=info.PlaybackType().and_then(|v|v.Value()).ok();
        if kind==Some(MediaPlaybackType::Video){continue}
        let music=known(&id)||kind==Some(MediaPlaybackType::Music);
        candidates.push((id,status==Status::Playing,music,s));
    }
    let mut choice=CHOICE.lock().ok()?;
    if bound.is_none(){
        choice.available.clear();
        for (id,on,_,_) in &candidates {
            if let Some(row)=choice.available.iter_mut().find(|x|x.0==*id){row.1|=*on}
            else{choice.available.push((id.clone(),*on))}
        }
    }
    let mut ranked=Vec::new();
    for (id,on,music,s) in candidates {
        let Some(v)=score(&id,music,on,&choice,bound) else{continue};
        ranked.push((v,s));
    }
    ranked.sort_by_key(|(v,_)|std::cmp::Reverse(*v));
    Some(ranked.into_iter().map(|(_,s)|s).collect())
}

pub(crate) fn select(bound:Option<&str>)->Option<Session>{
    ranked(bound)?.into_iter().next()
}

// Only attempt the runner-up after the grace period. A temporarily empty
// title must not flip the display to a paused background player.
pub(crate) fn candidates(fallback:bool)->impl Iterator<Item=Session>{
    ranked(None).unwrap_or_default().into_iter().take(if fallback{2}else{1})
}

pub(crate) fn confirmed(id:&str){
    if let Ok(mut c)=CHOICE.lock(){if c.last!=id {c.last=id.into();}}
}

pub(crate) fn menu()->(Vec<crate::menu::Entry>,Vec<Option<String>>){
    use crate::menu::Entry;
    let c=CHOICE.lock().unwrap_or_else(|e|e.into_inner());
    let mut rows=vec![Entry::item(crate::i18n::t("Choose Player Automatically")).checked(c.preferred.is_none()),Entry::Sep];
    let mut ids=vec![None,None];
    for (id,on) in &c.available {
        let mut row=Entry::named(label(id)).checked(c.preferred.as_ref()==Some(id));
        if *on {row=row.gesture(crate::i18n::t("Playing"));}
        rows.push(row);ids.push(Some(id.clone()));
    }
    if let Some(id)=c.preferred.as_ref().filter(|s|!c.available.iter().any(|(a,_)|a==*s)){
        rows.push(Entry::named(label(id)).checked(true).gesture(crate::i18n::t("Offline")).enabled(false));
    }else if c.available.is_empty(){
        rows.push(Entry::item(crate::i18n::t("Start playback in a music app")).enabled(false));
    }
    (rows,ids)
}

pub(crate) fn choose(id:Option<String>){
    if let Ok(mut c)=CHOICE.lock(){c.preferred=id;}
    crate::widget_data::kick_media();
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn native_players_and_unknown_music(){
        for id in ["cloudmusic.exe","QQMusic.exe","Kugou.exe","kwmusic.exe","SodaMusic.exe","SpotifyAB.SpotifyMusic_123!Spotify",
            "AppleInc.AppleMusic_123!App","MusicBee.exe","foobar2000.exe"]{assert!(known(id),"{id}")}
        let c=Choice::default();
        assert!(score("NewPlayer",true,true,&c,None).is_some());
        assert!(score("Unknown",false,true,&c,None).is_none());
        for id in ["Chrome.123.Music","msedge.exe","Mozilla.Firefox_abc!spotify","Brave.exe","browser.cloudmusic.exe"]{
            assert!(score(id,true,true,&c,None).is_none());
        }
    }
    #[test]
    fn precedence_and_commands(){
        let mut c=Choice{last:"Spotify.exe".into(),..Default::default()};
        let rank=|id,on,c:&Choice|score(id,true,on,c,None);
        assert!(rank("Spotify.exe",true,&c)>rank("cloudmusic.exe",true,&c));
        assert!(rank("Spotify.exe",false,&c)<rank("cloudmusic.exe",true,&c));
        c.preferred=Some("QQMusic.exe".into());
        assert!(rank("QQMusic.exe",false,&c)>rank("Spotify.exe",true,&c));
        assert!(score("Spotify.exe",true,true,&c,Some("QQMusic.exe")).is_none());
    }
}
