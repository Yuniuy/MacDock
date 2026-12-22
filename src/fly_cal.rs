//! The clock extra: a month calendar (today marked, arrows step months, the title jumps back to today) with
//! rows for the notification centre and the date & time settings.

use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::flyout::{white, Cmd, Content, Ui};

const CELL: f32 = 44.;
const DAY: u32 = 100;
fn ordinal((y,m,d):(i32,i32,i32))->i32 {
    let n=y-1;
    n*365+n/4-n/100+n/400+(1..m).map(|v|days_in(y,v)).sum::<i32>()+d
}
const ID_PREV: u32 = 1;
const ID_NEXT: u32 = 2;
const ID_TITLE: u32 = 3;
const ID_NOTIF: u32 = 4;
const ID_SETTINGS: u32 = 5;

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

fn leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in(y: i32, m: i32) -> i32 {
    [31, if leap(y) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][(m - 1) as usize]
}

/// 0 = Sunday (Sakamoto).
fn weekday(y: i32, m: i32, d: i32) -> i32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d).rem_euclid(7)
}

fn today() -> (i32, i32, i32) {
    let t = unsafe { GetLocalTime() };
    (t.wYear as i32, t.wMonth as i32, t.wDay as i32)
}

/// Days from today to the next 25 December (0 on the day itself).
pub fn days_to_christmas(y: i32, m: i32, d: i32) -> i32 {
    let day_of_year = |y: i32, m: i32, d: i32| (1..m).map(|k| days_in(y, k)).sum::<i32>() + d;
    let today = day_of_year(y, m, d);
    let xmas = day_of_year(y, 12, 25);
    if today <= xmas {
        xmas - today
    } else {
        (if leap(y) { 366 } else { 365 }) - today + day_of_year(y + 1, 12, 25)
    }
}

/// The countdown line under the date while the Christmas theme is on.
pub fn christmas_line(y: i32, m: i32, d: i32) -> String {
    use crate::i18n::t;
    match days_to_christmas(y, m, d) {
        0 => t("Merry Christmas!").to_string(),
        1 => t("1 day until Christmas").to_string(),
        n if crate::i18n::lang() == crate::i18n::Lang::ZhCn => format!("距圣诞节还有 {n} 天"),
        n => format!("{n} {}", t("days until Christmas")),
    }
}

const XMAS_RED: (u8, u8, u8, u8) = (0xFF, 0x5A, 0x4F, 0xFF); // a warm red

pub struct CalFly {
    year: i32,
    month: i32,
    festive: bool,
    selected: Option<i32>,
    follow: bool,
}

impl CalFly {
    pub fn new() -> CalFly {
        let (y, m, _) = today();
        CalFly { year: y, month: m, selected:None, follow:true, festive: crate::config::Config::load().festive() }
    }

    fn step(&mut self, by: i32) {
        let i = self.year * 12 + (self.month - 1) + by;
        if !(1..=9999).contains(&i.div_euclid(12)) {return;}
        self.selected=None;
        self.follow=false;
        self.year = i.div_euclid(12);
        self.month = i.rem_euclid(12) + 1;
    }
}

impl Content for CalFly {
    fn width(&self) -> f32 {
        7.0 * CELL + 2.0 * 14.0 + 2.0 * 13.0
    }

    /// the day can roll over while open
    fn period_ms(&self) -> u32 {
        30_000
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let w = ui.w;
        let (ty, tm, td) = today();

        if self.follow {(self.year,self.month)=(ty,tm);}
        let zh=crate::i18n::lang()==crate::i18n::Lang::ZhCn;
        let heads=if zh {["日","一","二","三","四","五","六"]} else {["S","M","T","W","T","F","S"]};
        let title=if zh {format!("{}年 {}月",self.year,self.month)} else {format!("{} {}",MONTHS[self.month as usize-1],self.year)};
        let center=|ui:&mut Ui,x:f32,y:f32,t:&str,size:f32,c| {
            let tw=ui.smooth_label_width(t,size);
            ui.smooth_label_mid(x-tw/2.,y,t,size,c,None);
        };
        ui.hit(ID_TITLE,0.,0.,w-116.,34.);
        if zh {
            let month=format!("{}月",self.month);
            ui.heading(5.,17.,&month,23.,Some(78.));
            let offset=ui.smooth_label_width(&month,23.)+18.;
            ui.smooth_label_mid(offset,18.,&format!("{}年",self.year),15.,white(185),Some(w-120.-offset));
        } else {ui.heading(6.,17.,&title,18.,Some(w-123.));}
        ui.inset(w-114.,1.,114.,32.,false,false);
        for (id,x,g) in [(ID_PREV,w-114.,'\u{E76B}'),(ID_NEXT,w-32.,'\u{E76C}')] {
            if ui.hit(id,x,1.,32.,32.) {ui.circle(x+16.,17.,15.,white(35));}
            ui.glyph(x+16.,17.,g,12.,white(235));
        }
        let hot=ui.hit(ID_TITLE,w-82.,2.,50.,30.);
        ui.fill(w-82.,3.,50.,28.,14.,white(if hot {59}else{27}));
        center(ui,w-57.,17.,if zh {"今天"}else{"Today"},12.5,white(250));
        for (i,d) in heads.iter().enumerate() {
            center(ui,(i as f32+0.5)*CELL,58.,d,12.,if i==0||i==6{(255,165,160,255)}else{white(200)});
        }
        ui.line(8.,72.,w-8.,72.,0.75,white(46));
        let mut y=78.;

        // the grid: always 6 rows so the panel never changes height while stepping months
        let first = weekday(self.year, self.month, 1);
        let n = days_in(self.year, self.month);
        let (py, pm) = if self.month == 1 { (self.year - 1, 12) } else { (self.year, self.month - 1) };
        let prev_n = days_in(py, pm);
        let rh = 36.;
        for cell in 0..42 {
            let (col, row) = (cell % 7, cell / 7);
            let d = cell - first + 1;
            let (num, inside) = if d < 1 {
                (prev_n + d, false)
            } else if d > n {
                (d - n, false)
            } else {
                (d, true)
            };
            let (cx, cy) = (col as f32 * CELL + CELL / 2.0, y + row as f32 * rh + rh / 2.0);
            let is_today = inside && (self.year, self.month, d) == (ty, tm, td);
            let selected=inside && self.selected==Some(d);
            let hot=ui.hit(DAY+cell as u32,cx-CELL/2.,cy-rh/2.,CELL,rh);
            if is_today {
                ui.circle(cx,cy,16.5,(255,73,79,49));
                ui.circle(cx,cy,14.5,XMAS_RED);
                ui.outline(cx-14.5,cy-14.5,29.,29.,14.5,0.9,white(78));
            }
            else if selected || hot {ui.circle(cx,cy,15.,white(if selected {50}else{25}));}
            if selected {ui.outline(cx-15.,cy-15.,30.,30.,15.,1.,white(180));}
            let alpha=if is_today||selected||hot {255} else if !inside {74} else if col==0||col==6 {171}else{246};
            center(ui,cx,cy,&num.to_string(),14.,white(alpha));
            if self.festive && inside && self.month==12 && d==25 && !is_today {
                ui.circle(cx,cy+12.,2.,XMAS_RED);
            }
        }
        y+=6.*rh+10.;
        ui.inset(0.,y+3.,w,64.,false,false);
        let date=self.selected.map_or((ty,tm,td),|d|(self.year,self.month,d));
        let (yr,m,d)=date;
        let index=weekday(yr,m,d) as usize;
        let day=d.to_string();
        let dw=ui.smooth_label_width(&day,26.);
        ui.fill(10.,y+13.,44.,44.,13.,white(238));
        ui.fill(10.,y+13.,44.,14.,7.,XMAS_RED);
        ui.fill(10.,y+20.,44.,5.,0.,XMAS_RED);
        ui.smooth_label_mid(32.-dw/2.,y+39.5,&day,26.,(25,28,36,255),None);
        let label=if zh {format!("{m}月  星期{}",heads[index])}
            else {format!("{} · {}", &MONTHS[m as usize-1][..3],DAYS[index])};
        ui.heading(65.,y+26.,&label,14.,Some(w-150.));

        let diff=ordinal(date)-ordinal((ty,tm,td));
        let sub=if diff==0 && self.festive {christmas_line(ty,tm,td)}
            else if zh {match diff {0=>"今天".into(),1=>"明天".into(),-1=>"昨天".into(),n if n>0=>format!("{n} 天后"),n=>format!("{} 天前",-n)}}
            else {match diff {0=>"Today".into(),1=>"Tomorrow".into(),-1=>"Yesterday".into(),n if n>0=>format!("In {n} days"),n=>format!("{} days ago",-n)}};
        ui.smooth_label_mid(65.,y+47.,&sub,12.,white(186),Some(w-150.));
        for (id,x,g) in [(ID_NOTIF,w-63.,'\u{EA8F}'),(ID_SETTINGS,w-21.,'\u{E713}')] {
            ui.symbol_button(id,x-3.,y+35.,g);
        }
        y+69.
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            ID_PREV => self.step(-1),
            ID_NEXT => self.step(1),
            ID_TITLE => {
                let (y,m,_)=today();
                (self.year,self.month)=(y,m);
                self.follow=true;
                self.selected=None;
            }
            100..=141 => {
                let mut d=(id-DAY) as i32-weekday(self.year,self.month,1)+1;
                let n=days_in(self.year,self.month);
                if d<1 {
                    if (self.year,self.month)==(1,1) {return Cmd::None;}
                    self.step(-1);
                    d+=days_in(self.year,self.month);
                } else if d>n {
                    if (self.year,self.month)==(9999,12) {return Cmd::None;}
                    self.step(1);
                    d-=n;
                }
                self.selected=Some(d);
                self.follow=false;
            }
            ID_NOTIF => return Cmd::Notices,
            ID_SETTINGS => return Cmd::Launch("ms-settings:dateandtime".into()),
            _ => {}
        }
        Cmd::None
    }

    fn wheel(&mut self, delta: i32) {
        self.step(if delta > 0 { -1 } else { 1 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_dates() {
        let mut c=CalFly{year:2024,month:2,follow:false,selected:None,festive:false};
        c.click(DAY+32,0.);
        assert_eq!(c.selected,Some(29));
        c.click(DAY+33,0.);
        assert_eq!((c.year,c.month,c.selected),(2024,3,Some(1)));
        c.click(DAY+4,0.);
        assert_eq!((c.year,c.month,c.selected),(2024,2,Some(29)));
        assert_eq!(ordinal((2024,3,1))-ordinal((2024,2,28)),2);
        c.click(ID_TITLE,0.);
        assert!(c.follow && c.selected.is_none());
    }

    #[test]
    #[ignore]
    fn calendar_live() {
        crate::i18n::set("zh-CN");
        let mut c=CalFly::new();
        for s in [1.,1.25,1.5,2.] {
            let (pm,spots)=crate::flyout::control_preview(&mut c,s);
            if s==1.5 {assert!(crate::gfx::save_png("target/calendar-v15.png",pm.width(),pm.height(),pm.data()));}
            assert_eq!(spots.iter().filter(|v|v.id>=DAY).count(),42);
        }
        crate::i18n::set("en");
    }

    #[test]
    fn christmas_countdown() {
        assert_eq!(days_to_christmas(2026, 11, 30), 25);
        assert_eq!(days_to_christmas(2026, 12, 1), 24);
        assert_eq!(days_to_christmas(2026, 12, 25), 0);
        assert_eq!(days_to_christmas(2026, 12, 26), 364);
        assert_eq!(days_to_christmas(2027, 12, 31), 360); // into 2028, a leap year
    }
}
