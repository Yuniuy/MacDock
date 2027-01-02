//! 分组切换、异步恢复和前台跟随。窗口标记由 window 管理，轨迹和交接由 flight 管理。
use super::{
    cancel, dock_pose, eligible, fit, select, snap, timer, Flight, Id, Pose, Rail, FOLLOW, RESTORE_CHECK, RETURN,
    SETTLE, START,
};
use crate::shell;
use std::time::Instant;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic};

// 分屏落屏后 Snap Assist 面板的合理操作窗口。期间外部恢复不套用保存的位置。
const SNAP_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

impl Rail {
    pub(super) fn wallpaper(&mut self, focus: bool) {
        if self.blocked || !self.engaged || self.drag.is_some() {
            return;
        }
        if self.pending().is_some_and(|id| !id.valid()) {
            self.target_gone();
            return;
        }
        self.follow = None;
        for t in [FOLLOW, RETURN, START] {
            cancel(self.host, t);
        }
        timer(self.host, SETTLE, 120);
        if let Some(id) = self.peek.take() {
            if id.marked() && select(&mut self.groups, id, false) {
                self.flight = Flight::sweep(self.screen, &self.groups[0], true, self.flight.take());
                self.launch(focus);
            }
            return;
        }
        self.prune_restores();
        let Some(group) = self.groups.first_mut() else {
            return;
        };
        if !group.iter().all(|e| {
            e.id.marked()
                || (e.id.valid()
                    && unsafe { eligible(e.id.0) }
                    && (!unsafe { IsIconic(e.id.0).as_bool() } || self.restoring.iter().any(|v| v.0 == e.id)))
        }) {
            return;
        }
        for e in group.iter_mut() {
            e.remember();
        }
        self.intent = None;
        self.flight = Flight::sweep(self.screen, group, false, self.flight.take());
        // Before a switch has submitted a frame the outgoing window is
        // deliberately still visible. Shift-joining can also leave a visible
        // peer in a group whose lead is already parked. Cover both cases.
        self.park_from(0);
        if self.groups[0].iter().all(|e| e.id.marked()) {
            self.peek = Some(self.groups[0][0].id);
        } else {
            self.flight = None;
            self.restore_group();
        }
        if self.open {
            self.paint();
        }
    }
    pub(super) fn prune_restores(&mut self) {
        // ShowWindowAsync belongs to the other UI thread. A time limit is not
        // an acknowledgement. Forget the request on a real visibility change,
        // destruction, or a newer, independent minimize (see minimize_event).
        self.restoring.retain(|&(id, _)| id.valid() && !id.marked() && unsafe { IsIconic(id.0).as_bool() });
    }
    fn restore_group(&mut self) {
        self.prune_restores();
        let grace = self.snap_grace.is_some_and(|at| at.elapsed() < SNAP_GRACE);
        for e in self.groups[0].iter().rev() {
            if !e.id.marked() {
                continue;
            }
            // 宽限期内的恢复来自 Snap Assist：只摘标记，让 Windows 完成贴靠。
            if grace {
                e.id.unmark();
                continue;
            }
            e.restore();
            if !e.id.marked() && unsafe { IsIconic(e.id.0).as_bool() } {
                self.restoring.push((e.id, unsafe { windows::Win32::System::SystemInformation::GetTickCount() }));
            }
        }
    }
    pub(super) fn apply(&mut self, focus: bool) {
        if self.blocked || self.groups.is_empty() || !self.groups[0][0].id.valid() {
            return;
        }
        let active = self.groups[0][0].id;
        if unsafe { IsIconic(active.0).as_bool() } && !active.marked() {
            return;
        }
        self.peek = None;
        self.engaged = true;
        self.restore_group();
        if focus && active.valid() {
            shell::focus_window(active.0);
        }
        self.park_background();
    }
    // Keep the selected group parked until its DWM preview reaches the
    // saved bounds. No opacity/style changes to foreign windows.
    pub(super) fn launch(&mut self, focus: bool) {
        self.launch_as(focus.then(shell::FocusRequest::claim));
    }
    fn launch_as(&mut self, request: Option<shell::FocusRequest>) {
        let focus = request.is_some();
        if let Some(req) = request {
            self.focus = req;
        }
        for t in [FOLLOW, RETURN, START, SETTLE, RESTORE_CHECK] {
            cancel(self.host, t);
        }
        self.follow = None;
        self.intent = None;
        let id = self.groups[0][0].id;
        if let Some(f) = self.flight.as_mut().filter(|_| id.parked()) {
            self.intent = Some((id, focus));
            f.start = Instant::now();
            self.peek = None;
            // Only a real outgoing window needs one composited cover frame.
            // An in-flight preview is already covered, even on reversal.
            f.priming =
                f.outgoing.is_some_and(|out| !out.marked() && out.valid() && !unsafe { IsIconic(out.0).as_bool() });
            if !f.priming {
                self.park_background();
            }
            self.hot = None;
            self.sync_sidebar();
            return;
        }
        self.flight = None;
        self.apply(focus && self.focus.current());
        self.hot = None;
        self.sync_sidebar();
    }
    pub(super) fn retain_live(&mut self) {
        for group in &mut self.groups {
            group.retain(|e| e.id.valid());
        }
        self.groups.retain(|g| !g.is_empty());
    }
    pub(super) fn target_gone(&mut self) {
        let previous = self.flight.as_ref().and_then(|f| f.outgoing);
        let focus = self.intent.take().is_some_and(|v| v.1) && self.focus.current();
        let mut flight = self.flight.take();
        let surviving_peer = self.groups.first().is_some_and(|g| {
            g.iter().skip(1).any(|e| e.id.valid() && !e.id.marked() && !unsafe { IsIconic(e.id.0).as_bool() })
        });
        self.retain_live();
        // Never scan another app in as a replacement or pull back a window
        // minimized by its owner. Prefer the former group, then a parked peer.
        if let Some(id) = previous.filter(|v| !surviving_peer && v.valid()) {
            select(&mut self.groups, id, false);
        }
        if let Some(id) = self.groups.first().map(|g| g[0].id) {
            if id.marked() {
                let fg = unsafe { GetForegroundWindow() };
                let return_focus = focus && (fg.is_invalid() || crate::is_desktop(fg));
                // A closed destination invalidates only its own track. Follow the
                // departing group back from its submitted pose on the same host.
                if let Some(f) = flight.as_mut().filter(|_| id.parked()) {
                    if let Some(origin) = f.find(id).map(|t| t.last.get()) {
                        if f.redirect(self.screen, origin, self.return_slot(), &[], &self.groups[0]) {
                            self.flight = flight;
                            self.launch(false);
                            if let Some(intent) = self.intent.as_mut() {
                                intent.1 = return_focus;
                            }
                            return;
                        }
                    }
                }
                self.restore_group();
                if return_focus && id.valid() {
                    shell::focus_window(id.0);
                }
            }
        }
        if self.open {
            self.paint();
        }
        self.sync_sidebar();
    }
    pub(super) fn needs_frame(&self) -> bool {
        self.animating || self.flight.as_ref().is_some_and(|f| !f.waiting || !crate::flyout::motion())
    }
    pub(super) fn frame(&mut self) {
        let moving = self.animating;
        if let Some(f) = &mut self.flight {
            if f.priming && !f.submitted {
                f.submitted = true;
            } else if !f.waiting || !crate::flyout::motion() {
                self.motion_tick();
            }
        }
        if moving && self.animating {
            self.animate();
        }
    }
    pub(super) fn park_background(&mut self) {
        self.prune_restores();
        self.park_from(1);
    }
    fn park_from(&mut self, first: usize) {
        for g in self.groups.iter_mut().skip(first) {
            for e in g {
                if unsafe { IsIconic(e.id.0).as_bool() } {
                    if let Some(i) = self.restoring.iter().position(|v| v.0 == e.id) {
                        e.id.park_after(true);
                        if e.id.marked() {
                            self.restoring.swap_remove(i);
                        }
                    }
                    continue;
                }
                // Windows 分屏窗口留在桌面上，不进台前调度。
                if snap::window(e.id.0) {
                    continue;
                }
                e.remember();
                e.id.park();
            }
        }
    }
    pub(super) fn choose(&mut self, id: Id, join: bool, slot: usize) {
        if !id.valid() || self.blocked || !unsafe { eligible(id.0) } {
            return;
        }
        // A modal dialog, close or external restore may have arrived during a drag.
        if self.groups.iter().flatten().any(|e| !e.id.valid()) {
            self.retain_live();
        }
        let id = if !join && self.groups.first().is_some_and(|g| g[0].id == id && g.len() > 1) {
            self.groups[0][1].id
        } else {
            id
        };
        self.request(id, join, Some(slot));
    }
    // Both the Dock and sidebar submit an intent here. On the compact rail
    // the outgoing workspace trades places with the clicked card. Other
    // cards keep their locations, including during repeated A-B-A switches.
    pub(super) fn request(&mut self, id: Id, join: bool, slot: Option<usize>) -> bool {
        self.request_as(id, join, slot, None, None)
    }
    pub(super) fn request_as(
        &mut self,
        id: Id,
        join: bool,
        slot: Option<usize>,
        request: Option<shell::FocusRequest>,
        dock: Option<RECT>,
    ) -> bool {
        if self.blocked || !id.valid() || request.is_some_and(|f| !f.current()) {
            return false;
        }
        if self.pending() == Some(id) {
            self.intent = Some((id, true));
            self.focus = request.unwrap_or_else(shell::FocusRequest::claim);
            return true;
        }
        let slot = slot.filter(|&i| self.open && i < self.visible && self.rows.ids[i] == Some(id));
        let side = self.return_slot();
        let from = slot.and_then(|i| self.cards[i]).filter(|v| v.0 == id).map(|(_, mut pose)| {
            if self.painted.is_none_or(|at| at.elapsed().as_millis() > 80) {
                pose.velocity = [0.; 4];
                pose.alpha.speed = 0.;
            }
            pose
        });
        // A visible group can have been resized since its last scan. Capture
        // its true departing bounds before constructing the first preview.
        if self.peek.is_none() && self.pending().is_none() {
            if let Some(group) = self.groups.first_mut() {
                for e in group {
                    e.remember();
                }
            }
        }
        let old = self.groups.first().map(|g| g[0].id);
        let changed = !self.groups.first().is_some_and(|g| g.iter().any(|e| e.id == id));
        let mut to = side;
        if let Some(i) = slot.filter(|&i| {
            !join
                && changed
                && self.wide()
                && !self.arc()
                && self.base() == 1
                && self.groups.get(i + 1).is_some_and(|g| g[0].id == id)
        }) {
            self.groups.swap(0, i + 1);
            to.top += self.pitch() * i as i32;
            to.bottom += self.pitch() * i as i32;
        } else if !select(&mut self.groups, id, join) {
            return false;
        }
        let mut last = self.flight.take();
        let retarget_peer = self.intent.take().is_some() && !changed && id.marked();
        // 创建轨迹会立刻显示首帧。真实窗口已经恢复时，不能先创建再丢弃。
        if !id.parked() {
            drop(last);
            self.launch_as(Some(request.unwrap_or_else(shell::FocusRequest::claim)));
            return true;
        }
        if !changed && self.peek.is_some() && last.is_some() {
            // A Dock click can reverse a desktop sweep just like a second tap.
            self.flight = Flight::sweep(self.screen, &self.groups[0], true, last);
        } else if changed || self.peek.is_some() || retarget_peer {
            let out = if join || self.peek.is_some() {
                &[][..]
            } else {
                self.groups.iter().skip(1).find(|g| Some(g[0].id) == old).map_or(&[][..], Vec::as_slice)
            };
            let incoming = &self.groups[0];
            // The clicked Dock icon and a rail card are distinct spatial origins.
            // An already moving window still inherits the last submitted pose in Flight.
            let from = dock
                .and_then(|icon| dock_pose(icon, self.screen, incoming[0].bounds))
                .or(from)
                .unwrap_or_else(|| Pose::new(fit(side, incoming[0].bounds)));
            self.flight = if last.as_mut().is_some_and(|f| f.redirect(self.screen, from, to, out, incoming)) {
                last.take()
            } else {
                Flight::group(self.screen, from, to, out, incoming, last.as_ref())
            };
        }
        self.launch_as(Some(request.unwrap_or_else(shell::FocusRequest::claim)));
        true
    }
    pub(super) fn follow(&mut self) {
        let Some(id) = self.follow.take() else { return };
        if self.peek.is_none() && self.engaged && self.groups.first().is_some_and(|g| g[0].id == id) && !id.marked() {
            return;
        }
        if self.blocked || !id.valid() || unsafe { GetForegroundWindow() } != id.0 {
            return;
        }
        if crate::desktop_slide::active() || crate::desktop_slide::recent() {
            self.follow = Some(id);
            timer(self.host, FOLLOW, 450);
            return;
        }
        let apps = self.shell.app_windows();
        if unsafe { GetForegroundWindow() } == id.0 && id.valid() {
            self.follow_visible(id, apps);
        }
    }
    pub(super) fn follow_visible(&mut self, id: Id, apps: Vec<shell::AppWindow>) {
        if !apps.iter().any(|a| a.hwnd == id.0 && a.pid == id.1) {
            return;
        }
        self.intent = None;
        self.update_entries(apps);
        if select(&mut self.groups, id, false) {
            self.accept_visible(false);
        } else {
            self.flight = None;
            if self.open {
                self.paint();
            }
        }
    }

    /// 真实窗口先于切换动画出现。保留其余出场轨迹，立即撤掉目标的副本。
    pub(super) fn accept_visible(&mut self, focus: bool) {
        self.intent = None;
        let slot = self.return_slot();
        if !self.flight.as_mut().is_some_and(|f| crate::flyout::motion() && f.yield_to(&self.groups[0], slot)) {
            self.flight = None;
        }
        self.apply(focus);
        self.hot = None;
        if self.open {
            self.paint();
        }
        self.sync_sidebar();
    }
}
