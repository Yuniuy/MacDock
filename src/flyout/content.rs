//! 浮层面板的输入事件、动作指令与内容协议定义。

use windows::Win32::Foundation::HWND;

use super::ui::{Spot, Ui};

pub(crate) const PANEL_FILL: (u8, u8, u8, u8) = (0x1C, 0x1C, 0x1F, 0xF2);

pub enum FlyEv {
    AppDrop(i32, i32, String),
    Glass,
    Move(i32, i32),
    Leave,
    Down(i32, i32),
    Up(i32, i32),
    /// 取消按压状态；参数为 true 表示强制取消（WM_CANCELMODE），false 表示仅在不再持有鼠标捕获时取消（WM_CAPTURECHANGED）。
    CancelPress(bool),
    RightDown(i32, i32),
    RightUp(i32, i32),
    Wheel(i32),
    /// horizontal wheel: a sideways two-finger swipe on a touchpad (positive = towards the right)
    HWheel(i32),
    Char(char),
    Ime(String),
    Key(u32),
    Deactivated,
    MenuEscape,
    MenuOutside,
    TrayCheck,
    Tick,
    Data,
}

/// What a panel asks for after an input.
pub enum Cmd {
    TrayMenu(u32),
    None,
    Close,
    /// close and open this target (ms-settings: page, app)
    Launch(String),
    /// Control Center's Wi-Fi row: swap to the Wi-Fi flyout
    OpenWifi,
    Overview,
    Stage,
    /// close and keep this app in the dock
    Pin(String),
    Manage(String, usize, (i32, i32)),
    /// close and put this text on the clipboard (Spotlight's sums)
    Copy(String),
    /// window panels only (traffic lights): minimize, and fill the screen / back
    Minimize,
    Zoom,
    /// close and open MacDock's Settings
    Settings,
}

/// One extra's body.
pub trait Content {
    /// A fixed-height panel can skip the full scratch surface and measure pass.
    fn fixed_height(&self) -> Option<f32> {
        None
    }
    fn frost_radius(&self) -> Option<f32> {
        None
    }
    fn panel_fill(&self) -> (u8, u8, u8, u8) {
        PANEL_FILL
    }
    fn quick_editor(&mut self, _: crate::dock::quick::editor::Editor) {}
    fn app_drop(&mut self, _: u32, _: String) {}
    fn editing_apps(&self) -> bool {
        false
    }
    fn sync_settings(&mut self, _: &crate::config::Config) {}
    /// Window width in DIPs, the 13 px shadow margin on both sides included (as Flyout.cs).
    fn width(&self) -> f32;
    /// Panel padding (left/right, top/bottom).
    fn padding(&self) -> (f32, f32) {
        (14.0, 14.0)
    }
    /// Paint everything; return the content height.
    fn draw(&mut self, ui: &mut Ui) -> f32;
    /// Screen coordinates of the lower-left corner of the clicked control, for anchored menus.
    fn click_at(&mut self, id: u32, fx: f32, _owner: HWND, _anchor: (i32, i32)) -> Cmd {
        self.click(id, fx)
    }
    fn click(&mut self, _id: u32, _fx: f32) -> Cmd {
        Cmd::None
    }
    fn right_press(&mut self, _id: Option<u32>) {}
    /// 右键释放时的物理屏幕坐标。延迟打开菜单时仍使用原来的屏幕与缩放。
    fn right_click_at(&mut self, id: u32, _screen: (i32, i32)) -> Cmd {
        self.right_click(id)
    }
    fn right_click(&mut self, _id: u32) -> Cmd {
        Cmd::None
    }
    /// A press started on this spot (sliders follow the mouse from here).
    fn press(&mut self, _id: u32, _fx: f32) {}
    fn drag(&mut self, _id: u32, _fx: f32) {}
    fn release(&mut self, _id: u32, _fx: f32) {}
    fn drop_on(&mut self, _from: u32, _to: u32) {}
    /// Mouse over a spot changed (the tray forwards it to the app).
    fn hover(&mut self, _id: Option<u32>) {}
    fn wheel(&mut self, _delta: i32) {}
    /// Redraw on every mouse move. A panel whose look under the mouse only changes when the spot under it
    /// changes says no, so moving across it costs nothing (Settings on a 1080p iGPU laptop, issue #7).
    fn redraw_on_move(&self) -> bool {
        true
    }
    fn hwheel(&mut self, _delta: i32) {}
    fn commit(&mut self, _s: &str) {}
    fn char(&mut self, _c: char) -> Cmd {
        Cmd::None
    }
    fn key(&mut self, _vk: u32) -> Cmd {
        Cmd::None
    }
    /// Timer period (0 = none) and what to do on it.
    fn period_ms(&self) -> u32 {
        0
    }
    fn tick(&mut self) {}
    /// A worker posted WM_FLY_DATA: pick up its results.
    fn data(&mut self) {}
    /// Screen rects of spots, for apps that anchor their popups to a tray icon.
    fn placed(&mut self, _spots: &[Spot], _origin: (i32, i32), _dpi: f32) {}
    fn closing(&mut self) {}
    /// The window exists (workers post WM_FLY_DATA to it).
    fn opened(&mut self, _hwnd: isize) {}
    /// Window panels: a press here (not on a spot) drags the window, like a title bar.
    fn drag_area(&self, _x: f32, _y: f32) -> bool {
        false
    }
    /// Full-screen panels (Launchpad) say yes and get the screen size in DIPs; they draw over the blurred
    /// wallpaper with no panel, and a click on nothing closes them.
    fn stage(&mut self, _w: f32, _h: f32) -> bool {
        false
    }
    /// Something is moving (a page sliding): keep ticking at the frame rate.
    fn animating(&self) -> bool {
        false
    }
    /// false when Reduce motion is on: no zoom on open.
    fn motion(&self) -> bool {
        true
    }
    /// A floating Liquid Glass window (the Apps window) of this fixed content height in DIPs: centred on the
    /// screen over a lens of what is behind it, springing in when it opens.
    fn glass(&self) -> Option<f32> {
        None
    }
    fn centered_work_area(&self) -> Option<(windows::Win32::Foundation::RECT, f64)> {
        None
    }
    /// A glass window that grows downward as it fills (Spotlight): its top at this fraction of the screen
    /// height, and the tallest it gets. The window is that tall from the start; the glass follows the content.
    fn glass_top(&self) -> Option<(f32, f32)> {
        None
    }
    /// Esc: close, unless the panel has something to undo first (a search).
    fn escape(&mut self) -> Cmd {
        Cmd::Close
    }
}
