//! The AI usage extra: how fast Claude Code and Codex are burning tokens (5 / 30 min), the last 24 hours,
//! and each provider's limits with the points used per 5 / 30 min and where the current pace ends up.
//! Data comes from ai_usage.rs (local logs only).

use std::sync::Arc;

use crate::ai_usage::{self, compact, model_name, span, Limit, Provider, Session, Summary};
use crate::flyout::{white, Cmd, Content, Ui};

pub const CLAUDE: (u8, u8, u8) = (0xE8, 0x8A, 0x5E);
pub const CODEX: (u8, u8, u8) = (0x4C, 0xC9, 0xB0);
const AG: (u8,u8,u8) = (174,158,255);
fn tint(name:&str)->(u8,u8,u8) {
    match name {"Codex"=>CODEX,"Antigravity"=>AG,_=>CLAUDE}
}
const GREEN: (u8, u8, u8) = (0x34, 0xC7, 0x59);
const AMBER: (u8, u8, u8) = (0xFF, 0x9F, 0x0A);
const RED: (u8, u8, u8) = (0xFF, 0x45, 0x3A);


/// Bar / ring colour for a used percentage.
pub fn level(pct: f64) -> (u8, u8, u8) {
    if pct >= 90.0 {
        RED
    } else if pct >= 70.0 {
        AMBER
    } else {
        GREEN
    }
}

fn a((r, g, b): (u8, u8, u8), alpha: u8) -> (u8, u8, u8, u8) {
    (r, g, b, alpha)
}

fn rate(r: f64) -> String {
    if r <= 0.0 {
        "0".into()
    } else if r < 10.0 {
        format!("{r:.1}")
    } else {
        compact(r)
    }
}

fn pts(p: f64) -> String {
    if p <= 0.0 {
        "0%".into()
    } else if p < 10.0 {
        format!("+{p:.1}%")
    } else {
        format!("+{p:.0}%")
    }
}

fn ago(secs: i64) -> String {
    if secs < 60 {
        crate::i18n::t("active now").into()
    } else {
        crate::i18n::fmt!("{} ago", "{}前", span(secs))
    }
}

pub struct AiFly {
    sum: Option<Arc<Summary>>,
    gen: u64,
    tab: usize,
}

impl AiFly {
    pub fn new() -> AiFly {
        AiFly { sum: ai_usage::summary(), gen: ai_usage::generation(), tab: 0 }
    }

    fn provider(&self, ui: &mut Ui, y: f32, p: &Provider, tint: (u8, u8, u8), now: i64) -> f32 {
        let w = ui.w;
        let x0 = 12.0;
        let iw = w - 24.0;
        let mut cy = y + 11.0;
        let title_h = ui.line_h(13.0, 600);

        // measure first (the card is drawn behind), then paint: two passes over the same layout
        let lab_h = ui.line_h(11.0, 500);
        let sub_h = ui.line_h(10.5, 400);
        let val_h = ui.line_h(16.0, 600);
        let note_h = if p.note.is_some() { lab_h + 6.0 } else { 0.0 };
        let limits_h: f32 = note_h + if p.limits.is_empty() {
            if p.block.is_some() { lab_h + 6.0 } else { 0.0 }
        } else {
            p.limits.iter().map(|l| lab_h + 5.0 + 5.0 + 6.0 + sub_h + if l.d30 > 0.0 { sub_h } else { 0.0 } + 10.0).sum()
        };
        let tiles_h = 7.0 + lab_h + 2.0 + val_h + 8.0;
        let card_h = 11.0 + title_h + 10.0 + limits_h + tiles_h + 12.0;
        ui.fill(0.0, y, w, card_h, 12.0, white(0x0E));

        // title row
        ui.circle(x0 + 4.0, cy + title_h / 2.0, 4.0, a(tint, 255));
        let tw = ui.text(x0 + 14.0, cy, p.name, 13.0, 600, white(0xF2), 0.0);
        if let Some(plan) = &p.plan {
            let pw = ui.text_w(plan, 10.0, 600) + 12.0;
            let px = x0 + 14.0 + tw + 8.0;
            ui.fill(px, cy + (title_h - 16.0) / 2.0, pw, 16.0, 8.0, white(0x14));
            ui.text_mid(px + 6.0, cy + title_h / 2.0, plan, 10.0, 600, white(0xA0), 0.0);
        }
        let status = if p.rate5() > 0.0 { crate::i18n::t("active now").to_string() } else if p.last > 0 { ago(now - p.last) } else { String::new() };
        let sw = ui.text_w(&status, 11.0, 400);
        let sc = if p.rate5() > 0.0 { a(GREEN, 255) } else { white(0x80) };
        ui.text_mid(x0 + iw - sw, cy + title_h / 2.0, &status, 11.0, 400, sc, 0.0);
        cy += title_h + 10.0;

        // limits
        if let Some(n) = &p.note {
            ui.text(x0, cy, &crate::i18n::fmt!("Limits: {n}", "额度：{n}"), 11.0, 500, a(AMBER, 255), iw);
            cy += lab_h + 6.0;
        }
        if p.limits.is_empty() {
            if let Some((start, tok)) = p.block {
                let t = crate::i18n::fmt!("5-hour block  ·  {} tokens  ·  ends in {}", "5 小时周期 · {} 词元 · {}后结束", compact(tok as f64), span(start + 5 * 3600 - now));
                ui.text(x0, cy, &t, 11.0, 500, white(0xB0), iw);
                cy += lab_h + 6.0;
            }
        }
        for l in &p.limits {
            cy = self.limit(ui, x0, cy, iw, l, now);
        }

        // tiles: 5 min, 30 min, today
        let gap = 6.0;
        let tw = (iw - gap * 2.0) / 3.0;
        let tiles = [
            (crate::i18n::t("5 min"), crate::i18n::fmt!("{} tok/s", "{} 词元/秒", rate(p.rate5()))),
            (crate::i18n::t("30 min"), crate::i18n::fmt!("{} tok/s", "{} 词元/秒", rate(p.rate30()))),
            (crate::i18n::t("Today"), crate::i18n::fmt!("{} tok", "{} 词元", compact(p.today as f64))),
        ];
        let th = tiles_h - 4.0;
        for (i, (lab, val)) in tiles.iter().enumerate() {
            let tx = x0 + i as f32 * (tw + gap);
            ui.fill(tx, cy, tw, th, 9.0, white(0x0C));
            ui.text(tx + 9.0, cy + 7.0, lab, 11.0, 500, white(0x90), tw - 14.0);
            let mut size = 16.0;
            while size > 10.0 && ui.text_w(val, size, 600) > tw - 12.0 {
                size -= 1.0;
            }
            ui.text(tx + 9.0, cy + 7.0 + lab_h + 2.0, val, size, 600, white(0xF2), tw - 12.0);
        }
        y + card_h
    }

    fn sessions(&self, ui: &mut Ui, mut y: f32, list: &[Session], now: i64) -> f32 {
        const MAX: usize = 4;
        let w = ui.w;
        let busy = list.iter().filter(|s| s.tok5 > 0).count();
        ui.text(0.0, y, crate::i18n::t("Sessions"), 12.0, 600, white(0xD0), 0.0);
        let head = if busy > 0 { crate::i18n::fmt!("{busy} working  ·  {} in 30 min", "{busy} 个进行中 · 半小时内共 {} 个", list.len()) } else { crate::i18n::fmt!("{} in 30 min", "半小时内共 {} 个", list.len()) };
        let hw = ui.text_w(&head, 11.0, 400);
        ui.text(w - hw, y + 1.0, &head, 11.0, 400, white(0x80), 0.0);
        y += ui.line_h(12.0, 600) + 6.0;
        let (t_h, s_h) = (ui.line_h(12.5, 600), ui.line_h(10.5, 400));
        let row_h = 7.0 + t_h + 1.0 + s_h + 7.0;
        for (i, se) in list.iter().take(MAX).enumerate() {
            let tint = tint(se.provider);
            if i>0 { ui.line(24.,y,w-10.,y,0.6,white(30)); }
            let cy = y + 7.0;
            // dot: provider colour, a halo while it burned tokens in the last 5 minutes
            let dx = 12.0;
            let dy = cy + t_h / 2.0;
            if se.tok5 > 0 {
                ui.circle(dx, dy, 6.5, a(tint, 0x40));
            }
            ui.circle(dx, dy, 4.0, a(tint, if se.tok5 > 0 { 255 } else { 0x90 }));
            let (rt, rc) = if se.tok5 > 0 {
                (crate::i18n::fmt!("{} tok/s", "{} 词元/秒", rate(se.rate5())), white(0xF2))
            } else {
                (crate::i18n::fmt!("idle {}", "已空闲{}", span(now - se.last)), white(0x70))
            };
            let rw = ui.text_w(&rt, 12.0, 600);
            ui.text(w - 10.0 - rw, cy, &rt, 12.0, 600, rc, 0.0);
            ui.smooth_label_mid(24.,dy,&se.title,12.5,white(243),Some(w-44.-rw));
            let mut sub = vec![];
            if !se.project.is_empty() && se.project != se.title {
                sub.push(se.project.clone());
            }
            if let Some(m) = &se.model {
                sub.push(model_name(m));
            }
            if let Some(b) = &se.branch {
                sub.push(b.clone());
            }
            sub.push(crate::i18n::fmt!("{} tok", "{} 词元", compact(se.total as f64)));
            ui.text(24.0, cy + t_h + 1.0, &sub.join("  ·  "), 10.5, 400, white(0x80), w - 34.0);
            y += row_h + 4.0;
        }
        if list.len() > MAX {
            let more = crate::i18n::fmt!("+{} more", "另有 {} 个", list.len() - MAX);
            ui.text(24.0, y, &more, 10.5, 400, white(0x70), 0.0);
            y += ui.line_h(10.5, 400) + 2.0;
        }
        y - 4.0
    }

    fn limit(&self, ui: &mut Ui, x0: f32, mut cy: f32, iw: f32, l: &Limit, now: i64) -> f32 {
        let lab_h = ui.line_h(11.0, 500);
        let sub_h = ui.line_h(10.5, 400);
        let c = level(l.used);
        ui.text(x0, cy, &crate::i18n::fmt!("{} limit", "{}额度", crate::i18n::t(&l.label)), 11.0, 500, white(0xB0), 0.0);
        let pct = format!("{:.0}%", l.used);
        let pw = ui.text_w(&pct, 11.0, 600);
        ui.text(x0 + iw - pw, cy, &pct, 11.0, 600, a(c, 255), 0.0);
        cy += lab_h + 5.0;
        ui.fill(x0, cy, iw, 5.0, 2.5, white(0x14));
        let fw = (iw * (l.used.clamp(0.0, 100.0) / 100.0) as f32).max(if l.used > 0.0 { 5.0 } else { 0.0 });
        ui.fill(x0, cy, fw, 5.0, 2.5, a(c, 255));
        cy += 5.0 + 6.0;
        let mut sub = crate::i18n::fmt!("{} / 5 min  ·  {} / 30 min", "5 分钟 {} · 30 分钟 {}", pts(l.d5), pts(l.d30));
        if l.resets_at > now {
            sub += &crate::i18n::fmt!("  ·  resets in {}", " · {}后重置", span(l.resets_at - now));
        }
        ui.text(x0, cy, &sub, 10.5, 400, white(0x80), iw);
        cy += sub_h;
        if l.d30 > 0.0 {
            // where the 30-minute pace ends up before the window resets
            let per_s = l.d30 / 1800.0;
            let eta = ((100.0 - l.used).max(0.0) / per_s) as i64;
            let (t, col) = if l.resets_at > now && eta >= l.resets_at - now {
                (crate::i18n::t("At this pace it lasts until the reset").to_string(), white(0x80))
            } else {
                (crate::i18n::fmt!("At this pace the limit is hit in {}", "按当前速度，{}后将用尽额度", span(eta)), a(if eta < 3600 { RED } else { AMBER }, 255))
            };
            ui.text(x0, cy, &t, 10.5, 500, col, iw);
            cy += sub_h;
        }
        cy + 10.0
    }
}

impl Content for AiFly {
    fn width(&self) -> f32 {
        416.0
    }
    fn padding(&self) -> (f32, f32) {
        (16.0, 14.0)
    }
    fn period_ms(&self) -> u32 {
        2000
    }
    fn tick(&mut self) {
        let g = ai_usage::generation();
        if g != self.gen || self.sum.is_none() {
            self.gen = g;
            self.sum = ai_usage::summary();
        }
    }
    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            10..=13 => { self.tab=(id-10) as usize; Cmd::None }
            1 => Cmd::Launch(crate::config::path()),
            _ => Cmd::None,
        }
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let w = ui.w;
        let Some(s) = self.sum.clone() else {
            ui.text_mid(0.0, 10.0, crate::i18n::t("AI Usage"), 13.5, 600, white(0xF2), 0.0);
            return 20.0 + 12.0 + ui.text(0.0, 32.0, crate::i18n::t("Reading logs…"), 11.5, 400, white(0x80), 0.0).min(0.0) + ui.line_h(11.5, 400);
        };
        let now = ai_usage::now();
        let zh=crate::i18n::lang()==crate::i18n::Lang::ZhCn;
        let tr=|cn:&'static str,en:&'static str| if zh {cn}else{en};
        let active=[None,Some("Codex"),Some("Antigravity"),Some("Claude Code")][self.tab];
        let chosen:Vec<_>=s.providers().filter(|p|active.is_none_or(|v|v==p.name)).collect();
        let total:u64=chosen.iter().map(|p|p.today).sum();
        let speed:f64=chosen.iter().map(|p|p.rate5()).sum();
        let average:f64=if self.tab==0 {s.rate30()} else {chosen.iter().map(|p|p.rate30()).sum()};
        let right=|ui:&mut Ui,x:f32,y:f32,t:&str,sz:f32,c| {
            let len=ui.smooth_label_width(t,sz);
            ui.smooth_label_mid(x-len,y,t,sz,c,None);
        };
        ui.heading(2.,13.,tr("AI 用量","AI usage"),18.,None);
        let state=if speed>0. {tr("使用中","Active")} else {tr("空闲","Idle")};
        let sw=ui.smooth_label_width(state,11.5);
        ui.circle(w-sw-12.,13.,3.,if speed>0. {a(CODEX,255)} else {white(116)});
        right(ui,w-1.,13.,state,11.5,white(206));
        ui.fill(0.,38.,w,32.,16.,(4,10,27,76));
        ui.outline(0.,38.,w,32.,16.,0.75,white(34));
        let mut x=3.;
        for (i,(label,share)) in [(tr("总览","All"),0.19),("Codex",0.23),("Antigravity",0.34),("Claude",0.24)].into_iter().enumerate() {
            let width=(w-6.)*share;
            let hot=ui.hit(10+i as u32,x,38.,width,32.);
            if i==self.tab || hot {
                ui.fill(x,41.,width,26.,13.,white(if i==self.tab {53}else{16}));
                ui.outline(x,41.,width,26.,13.,0.7,white(48));
            }
            let tw=ui.smooth_label_width(label,12.5);
            ui.smooth_label_mid(x+(width-tw)*0.5,54.,label,12.5,white(if i==self.tab {255}else{190}),None);
            x+=width;
        }
        if chosen.is_empty() {
            ui.smooth_label_mid(5.,105.,tr("近 7 天未找到本机用量记录","No local usage in the last 7 days"),13.,white(200),Some(w-10.));
            return 139.;
        }
        ui.smooth_label_mid(3.,95.,tr("今日 Token","Tokens today"),12.,white(186),None);
        let digits=|v:u64| {
            let mut t=String::new();
            let raw=v.to_string();
            for (i,c) in raw.chars().enumerate(){
                if i>0 && (raw.len()-i)%3==0 {t.push(',');}
                t.push(c);
            }
            t
        };
        let value=digits(total);
        let sz=if total>=100_000_000 {26.}else{32.};
        ui.heading(1.,125.,&value,sz,Some(w-116.));
        right(ui,w-3.,107.,&format!("{} tok/s",rate(speed)),15.,white(246));
        right(ui,w-3.,130.,&format!("{}  {}",tr("30 分钟均速","30m avg"),rate(average)),11.5,white(164));
        let bins:[u64;24]=std::array::from_fn(|i|chosen.iter().map(|p|p.hourly[i]).sum());
        let peak=bins.iter().copied().max().unwrap_or(0).max(1) as f32;
        let width=(w-6.-23.*4.)/24.;
        for j in 0..3 {
            let y=157.+j as f32*30.;
            ui.line(3.,y,w-3.,y,0.6,white(32));
        }
        for i in 0..24 {
            let x=3.+i as f32*(width+4.);
            let mut y=217.;
            for p in &chosen {
                if p.hourly[i]==0 {continue;}
                let h=(60.*p.hourly[i] as f32/peak).max(1.8);
                y-=h;
                ui.fill(x,y,width,h,(h*0.5).min(3.),a(tint(p.name),230));
            }
            if bins[i]==0 {ui.fill(x,215.,width,2.,1.,white(56));}
        }
        ui.smooth_label_mid(3.,231.,tr("近 24 小时","Last 24 hours"),11.,white(170),None);
        right(ui,w-3.,231.,tr("现在","Now"),11.,white(170));
        let mut y=253.;
        if self.tab==0 {
            let height=chosen.len() as f32*54.+6.;
            ui.line(3.,y,w-3.,y,0.7,white(42));
            y+=3.;
            for p in &chosen {
                let id=match p.name {"Codex"=>11,"Antigravity"=>12,_=>13};
                if ui.hit(id,0.,y,w,54.) {ui.fill(3.,y,w-6.,54.,15.,white(19));}
                ui.circle(17.,y+27.,4.,a(tint(p.name),255));
                ui.heading(30.,y+18.,p.name,14.,None);
                let sub=if p.name=="Antigravity" {
                    format!("{} {} · {} {}",s.ag_stats.calls,tr("次生成","calls"),tr("缓存读取","cached"),compact(s.ag_stats.cache as f64))
                } else if let Some(l)=p.worst(){
                    format!("{} · {} {:.0}%",crate::i18n::t(&l.label),tr("已用","used"),l.used)
                } else {ago(now-p.last)};
                ui.smooth_label_mid(30.,y+36.,&sub,11.5,white(163),Some(w-155.));
                right(ui,w-30.,y+27.,&digits(p.today),14.,white(245));
                ui.glyph(w-14.,y+27.,'\u{E76C}',9.,white(148));
                y+=54.;
                if y<253.+height-4. {ui.line(30.,y,w-15.,y,0.65,white(32));}
            }
            y+=17.;
        } else if self.tab==2 {
            let ag=&s.ag_stats;
            ui.fill(0.,y,w,142.,19.,(7,15,33,72));
            for (i,(label,n)) in [(tr("生成次数","Generations"),ag.calls),(tr("输入（含缓存写入）","Input incl. cache writes"),ag.input),
                (tr("输出（含推理）","Output incl. reasoning"),ag.output),(tr("缓存读取（单列）","Cache reads (separate)"),ag.cache)].into_iter().enumerate(){
                let cy=y+23.+i as f32*32.;
                ui.smooth_label_mid(16.,cy,label,13.,white(212),None);
                right(ui,w-16.,cy,&digits(n),14.,if i==3 {a(AG,255)}else{white(255)});
            }
            y+=158.;
        } else {
            let p=chosen[0];
            y=self.provider(ui,y,p,tint(p.name),now)+14.;
        }
        if s.ag_stats.incomplete && (self.tab==0 || self.tab==2) {
            ui.smooth_label_mid(3.,y+8.,tr("部分记录暂不可读，将自动重试","Partial data · retrying"),12.,a(AMBER,255),None);
            y+=25.;
        }
        let sessions:Vec<_>=s.sessions.iter().filter(|se|active.is_none_or(|v|v==se.provider)).cloned().collect();
        if !sessions.is_empty(){y=self.sessions(ui,y,&sessions,now)+13.;}
        let note=if self.tab==2 {tr("本机生成记录 · 不代表官方剩余额度","Local activity · not a quota reading")}
            else if self.tab==3 && s.claude.as_ref().is_some_and(|p|p.plan.is_none()&&p.limits.len()==1) {tr("Claude 周期额度为估算值","Claude window is estimated")}
            else {tr("合计不含缓存读取 · 速率取近 5 分钟均值","Cache reads excluded · 5m average rate")};
        ui.smooth_label_mid(2.,y+10.,note,11.,white(166),Some(w-68.));
        let hot=ui.hit(1,w-58.,y-3.,58.,26.);
        right(ui,w-3.,y+10.,tr("配置","Config"),12.,white(if hot {255}else{196}));
        y+24.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_usage::{Limit, Provider, Summary};

    fn save(fly: &mut AiFly, name: &str) {
        let (w, h, px) = crate::flyout::snapshot(fly, 1.25);
        let dir = std::env::var("SNAP_DIR").unwrap_or_else(|_| ".".into());
        assert!(crate::gfx::save_png(&format!("{dir}\\{name}.png"), w, h, &px));
    }

    #[test]
    #[ignore] // SNAP_DIR=<folder> cargo test --release ai_snap -- --ignored
    fn ai_snap() {
        crate::ai_usage::start(None, true, || {});
        let t = std::time::Instant::now();
        while crate::ai_usage::summary().is_none() && t.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        save(&mut AiFly::new(), "ai_real");

    }

    #[test]
    #[ignore]
    fn ai_dashboard_live() {
        crate::i18n::set("zh-CN");
        let now=ai_usage::now();
        let mut sum=Summary { now,
            antigravity:Some(Provider{name:"Antigravity",today:128635,hourly:std::array::from_fn(|i| ((i*47)%19) as u64*600),last:now,..Default::default()}),
            codex:Some(Provider{name:"Codex",today:854871,tok5:41200,last:now,hourly:std::array::from_fn(|i| ((i*11)%23) as u64*3500),..Default::default()}),
            ..Default::default()};
        sum.ag_stats.calls=12;
        sum.ag_stats.cache=871432;
        sum.ag_stats.input=119714;
        sum.ag_stats.output=8921;
        let mut f=AiFly{sum:Some(Arc::new(sum)),gen:0,tab:0};
        for id in [10,12] {
            f.click(id,0.);
            let (pm,spots)=crate::flyout::control_preview(&mut f,1.5);
            assert!(spots.len()>=5);
            assert!(crate::gfx::save_png(&format!("target/ai-{id}.png"),pm.width(),pm.height(),pm.data()));
        }
        crate::i18n::set("en");
    }

    #[test]
    #[ignore]
    fn ai_sample_snapshot() {
        let now = crate::ai_usage::now();
        let mut hourly = [0u64; 24];
        for (i, h) in hourly.iter_mut().enumerate() {
            *h = ((i as u64 * 7919) % 13) * 60_000;
        }
        let claude = Provider {
            name: "Claude Code", last: now - 20, tok5: 420_000, tok30: 1_900_000, today: 8_300_000,
            block: Some((now - 7200, 3_100_000)),
            limits: vec![
                Limit { label: "5-hour".into(), used: 78.0, resets_at: now + 3 * 3600, d5: 4.2, d30: 19.0 },
                Limit { label: "Weekly".into(), used: 65.0, resets_at: now + 3 * 86400, d5: 0.3, d30: 2.0 },
            ],
            plan: None, note: None, hourly,
        };
        let codex = Provider {
            name: "Codex", last: now - 900, tok5: 0, tok30: 55_000, today: 410_000, block: None,
            limits: vec![
                Limit { label: "5-hour".into(), used: 34.0, resets_at: now + 4000, d5: 0.0, d30: 3.0 },
                Limit { label: "Weekly".into(), used: 12.0, resets_at: now + 4 * 86400, d5: 0.0, d30: 0.5 },
            ],
            plan: Some("plus".into()), note: None, hourly: hourly.map(|h| h / 3),
        };
        let se = |provider, title: &str, project: &str, model: Option<&str>, last, tok5, total| Session {
            provider, title: title.into(), project: project.into(), model: model.map(String::from),
            branch: Some("master".into()), last, tok5, tok30: tok5 * 3, total,
        };
        let sessions = vec![
            se("Claude Code", "MacDock AI usage menu bar", "MacDock", Some("claude-opus-5-5"), now - 5, 300_000, 4_100_000),
            se("Claude Code", "Lintasi driver GPS report", "armada", Some("claude-sonnet-5-5"), now - 40, 120_000, 900_000),
            se("Codex", "Fix flaky routing tests", "RouteBench", Some("gpt-5.5-codex"), now - 900, 0, 55_000),
        ];
        let mut f = AiFly { sum: Some(Arc::new(Summary { now, claude: Some(claude), codex: Some(codex), sessions, ..Default::default() })), gen: 0, tab: 0 };
        save(&mut f, "ai_busy");
        crate::i18n::set("zh-CN");
        save(&mut f, "ai_busy_zh_cn");
        crate::i18n::set("en");
    }
}
