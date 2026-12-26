//! On-demand settings page. Only the editor owns these extra icon references.
use super::tr;
use crate::{
    fly_settings::{button, Change},
    flyout::{white, Ui},
    Ev,
};
use std::rc::Rc;
use tiny_skia::Pixmap;
use windows::Win32::Foundation::HWND;

pub enum Edit {
    Open,
    Trigger,
    Tap,
    Pick(usize),
    Move(usize, usize),
    Set(usize, String),
}
const BASE: u32 = 9150;
pub const DONE: u32 = 9160;
pub const TAP: u32 = 9162;
const REMOVE: u32 = 9161;
pub fn index(id: u32) -> Option<usize> {
    (BASE..BASE + 8).contains(&id).then(|| (id - BASE) as usize)
}
type App = (String, Option<Rc<Pixmap>>);
pub struct Editor {
    apps: [Option<App>; 8],
    invalid: bool,
    pub tap: bool,
}
fn submit(op: Edit) {
    crate::push(Ev::Settings(Change::Quick(op, HWND::default(), (0, 0))));
}
fn center(ui: &mut Ui, x: f32, y: f32, text: &str, size: f32, weight: i32, alpha: u8, max: f32) {
    let w = ui.text_w(text, size, weight).min(max);
    ui.text_mid(x - w / 2., y, text, size, weight, white(alpha), max);
}
fn slot(cx: f32, cy: f32, i: usize) -> (f32, f32) {
    let a = i as f32 * std::f32::consts::FRAC_PI_4;
    (cx + 149. * a.sin(), cy - 149. * a.cos())
}
fn icon(ui: &mut Ui, x: f32, y: f32, app: &App, w: f32) {
    if let Some(icon) = &app.1 {
        let s = w / icon.width().max(icon.height()) as f32;
        let (iw, ih) = (icon.width() as f32 * s, icon.height() as f32 * s);
        ui.image(icon, x - iw / 2., y - ih / 2., iw, ih);
    } else {
        center(
            ui,
            x,
            y,
            &app.0.chars().take(1).collect::<String>(),
            24.,
            600,
            230,
            w,
        );
    }
}
impl Editor {
    pub fn new(apps: [Option<App>; 8]) -> Self {
        Self {
            apps,
            invalid: false,
            tap: false,
        }
    }
    pub fn remove(&self, id: u32) {
        if let Some(i) = index(id).filter(|&i| self.apps[i].is_some()) {
            submit(Edit::Set(i, String::new()))
        }
    }
    pub fn move_to(&self, a: u32, b: u32) {
        if b == REMOVE {
            return self.remove(a);
        }
        if let (Some(i), Some(j)) = (index(a), index(b)) {
            if i != j && self.apps[i].is_some() {
                submit(Edit::Move(i, j))
            }
        }
    }
    pub fn file(&mut self, id: u32, path: String) {
        if let Some(i) = index(id) {
            self.invalid = !super::valid(&path) || !std::path::Path::new(&path).is_file();
            if !self.invalid {
                submit(Edit::Set(i, path));
            }
        }
    }
    pub fn draw(&mut self, ui: &mut Ui, x: f32, w: f32) {
        ui.text_mid(
            x + 5.,
            19.,
            tr("Quick Switcher", "快捷应用轮盘"),
            23.,
            700,
            white(250),
            w - 90.,
        );
        button(ui, DONE, x + w - 77., 5., 76., tr("Done", "完成"), true);
        ui.text_mid(
            x + 6.,
            50.,
            tr(
                "Click to choose an app. Drag to swap. Right-click to remove.",
                "点击选择应用，拖拽换位，右键移除。",
            ),
            12.5,
            400,
            white(195),
            w - 8.,
        );
        let (cx, cy) = (x + w * 0.5, 284.);
        if let Some(path) = crate::gfx::rrect(cx - 204., cy - 204., 408., 408., 204.) {
            ui.gradient(
                &path,
                (cx - 150., cy - 160.),
                (cx + 172., cy + 175.),
                &[
                    (0., (69, 94, 144, 200)),
                    (0.48, (39, 55, 91, 204)),
                    (1., (46, 48, 83, 190)),
                ],
            );
        }
        ui.outline(cx - 204., cy - 204., 408., 408., 204., 1., white(53));
        ui.fill(cx - 98., cy - 98., 196., 196., 98., (12, 18, 32, 145));
        ui.outline(cx - 98., cy - 98., 196., 196., 98., 1., white(37));
        let from = ui
            .pressed
            .and_then(index)
            .filter(|&i| self.apps[i].is_some());
        let mut hover = None;
        for (i, app) in self.apps.iter().enumerate() {
            let (sx, sy) = slot(cx, cy, i);
            let hot = ui.hit(BASE + i as u32, sx - 42., sy - 42., 84., 84.);
            if hot {
                hover = Some(i);
            }
            let active = hot && from != Some(i);
            let c = if active {
                (42, 139, 252, 195)
            } else {
                white(if app.is_some() { 17 } else { 8 })
            };
            ui.fill(sx - 38., sy - 38., 76., 76., 38., c);
            ui.outline(
                sx - 38.,
                sy - 38.,
                76.,
                76.,
                38.,
                1.,
                white(if active { 155 } else { 39 }),
            );
            if from == Some(i) {
                ui.fill(sx - 5., sy - 5., 10., 10., 5., white(95));
            } else if let Some(app) = app {
                icon(ui, sx, sy, app, if hot { 53. } else { 47. });
            } else {
                center(ui, sx, sy, "+", 28., 400, 180, 42.);
            }
        }
        button(
            ui,
            TAP,
            x + 4.,
            514.,
            (w - 200.).min(250.),
            if self.tap {
                tr("Side tap: previous app ✓", "侧键轻按切回上一应用 ✓")
            } else {
                tr("Side tap: off", "侧键轻按切换：关")
            },
            self.tap,
        );
        let danger = {
            let cx = x + w - 96.;
            let remove = ui.hit(REMOVE, cx - 92., 511., 184., 38.);
            let danger = remove && from.is_some();
            ui.fill(
                cx - 92.,
                511.,
                184.,
                38.,
                19.,
                if danger {
                    (199, 54, 73, 235)
                } else {
                    white(15)
                },
            );
            ui.outline(cx - 92., 511., 184., 38., 19., 1., white(32));
            center(
                ui,
                cx,
                530.,
                tr("Drag here to remove", "拖到这里移除"),
                13.,
                500,
                if danger { 255 } else { 190 },
                172.,
            );
            danger
        };
        let label = if danger {
            tr("Remove", "移出轮盘")
        } else if let Some(i) = from.or(hover) {
            self.apps[i]
                .as_ref()
                .map(|app| app.0.as_str())
                .unwrap_or(tr("Add app", "添加应用"))
        } else {
            tr("Arrange apps", "排列应用")
        };
        let detail = if let Some(i) = hover {
            if from.is_some_and(|a| a != i) {
                if self.apps[i].is_some() {
                    tr("Release to swap", "松开交换位置")
                } else {
                    tr("Release to move", "松开移动到这里")
                }
            } else {
                ["↑", "↗", "→", "↘", "↓", "↙", "←", "↖"][i]
            }
        } else {
            tr("Eight directions", "八个方向")
        };
        center(ui, cx, cy - 12., label, 17., 600, 251, 156.);
        center(ui, cx, cy + 19., detail, 13., 400, 177, 158.);
        let help = if self.invalid {
            tr(
                "Choose an .exe or .lnk file.",
                "请选择 .exe 程序或 .lnk 快捷方式。",
            )
        } else {
            tr(
                "Drop an .exe or .lnk onto any slot. Changes save automatically.",
                "可把程序或快捷方式拖入任意位置，修改自动保存。",
            )
        };
        center(ui, cx, 578., help, 12., 400, 183, w - 8.);
        if let (Some(i), Some((px, py))) = (from, ui.pointer()) {
            ui.fill(px - 33., py - 33., 66., 66., 33., (25, 38, 64, 222));
            icon(ui, px, py, self.apps[i].as_ref().unwrap(), 49.);
        }
    }
}
