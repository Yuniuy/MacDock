//! UI 线程分发跨区域事件。处理完成后将本轮配置同步到其他 Dock。
use super::*;

impl App {
    pub(super) fn handle(&mut self, e: Ev) -> bool {
        if matches!(e, Ev::WinApps | Ev::Spotlight | Ev::Notices) && shell::exclusive_fullscreen() {
            return true;
        }
        match e {
            Ev::Dock(source, de) => {
                if matches!(de, DockEv::Toasts) {
                    self.dock.handle(DockEv::Toasts);
                    for dock in &mut self.secondary {
                        dock.handle(DockEv::Toasts);
                    }
                    return true;
                }
                // The periodic desktop render can stall the entire animation.
                // Leave explicit wallpaper changes alone.
                if matches!(de, DockEv::WallpaperCheck) {
                    if source == self.dock.hwnd
                        && !desktop_slide::active()
                        && self.fly.is_none()
                        && !self.genie.as_ref().is_some_and(|g| g.busy())
                    {
                        let sig = gfx::wallpaper_sig();
                        gfx::wallpaper_probe(|| {
                            self.dock.check_wallpaper(sig);
                            for d in &mut self.secondary {
                                d.check_wallpaper(sig);
                            }
                        });
                    }
                    return true;
                }
                let primary = source == self.dock.hwnd;
                if !primary && matches!(de, DockEv::DisplayChanged) {
                    // A DPI change can be delivered only to the window on the affected monitor.
                    self.dock.handle(DockEv::DisplayChanged);
                    return true;
                }
                if primary && matches!(de, DockEv::DisplaySettled) {
                    desktop_slide::cancel();
                    if self.dock.cfg.hide_taskbar {
                        taskbar::hide();
                    }
                    self.dock.handle(de);
                    gfx::forget_desktop();
                    flyout::forget_backdrop();
                    self.refresh_displays(true);
                    stage::displays_settled();
                    self.update_fullscreen();
                    return true;
                }
                if primary && matches!(de, DockEv::Backdrop(true)) {
                    for d in &mut self.secondary {
                        d.handle(DockEv::Backdrop(true));
                    }
                }
                if primary && matches!(de, DockEv::Refresh) {
                    support::tick();
                    if self.fly.is_none() && self.win.is_none() {
                        flyout::release_closed_panels();
                    }

                    if !self.dock.cfg.hide_taskbar {
                        taskbar::retry_restore();
                    }
                    // 复用本轮的 Shell 身份查询。Explorer 进程不换 PID 也可能重建主任务栏。
                    let bar = taskbar::explorer_taskbar();
                    let recreated = self.explorer_bar != bar;
                    self.explorer_bar = bar;
                    if let Some(bar) = bar {
                        if self.dock.cfg.hide_taskbar {
                            taskbar::ensure_hidden(bar, recreated);
                        }
                        if recreated {
                            if let Some(g) = &mut self.genie {
                                g.handle(genie::GenieEv::Display);
                            }
                            gfx::forget_desktop();
                            flyout::forget_backdrop();
                            if let Some(b) = self.bar.as_mut() {
                                b.shell_restarted();
                            }
                            self.dock.shell_restarted();
                            for d in &mut self.secondary {
                                d.shell_restarted();
                            }
                        }
                        if let Some(b) = self.bar.as_mut() {
                            b.ensure_reservation();
                        }
                        self.dock.ensure_reservation();
                        for d in &mut self.secondary {
                            d.ensure_reservation();
                        }
                    }
                    // Explorer's ABN_FULLSCREENAPP is unreliable with its taskbar hidden: ask on every refresh
                    if geometry::retry_hook() {
                        crate::backdrop::layout_changed();
                    }
                    self.update_fullscreen();
                    widgets::check_weather_animation();
                    // Share weather data with the first configured weather card.
                    if snow::sync(self.dock.config()) {
                        self.dock.wake();
                        for d in &mut self.secondary {
                            d.wake();
                        }
                    }
                }
                let action = if primary {
                    self.dock.handle(de)
                } else {
                    let Some(d) = self.secondary.iter_mut().find(|d| d.hwnd == source) else { return true };
                    d.handle(de)
                };
                self.sync_config(source, true);
                if let Some(a) = action {
                    return self.act(a, source);
                }
            }

            Ev::Stage(h, msg, wp, point) => stage::event(h, msg, wp, point),
            Ev::Foreground(h) => {
                dock::quick::foreground(HWND(h as _));

                desktop_slide::foreground_changed(HWND(h as *mut _));
                // another window came to the front: a full-screen app arrived or was left. The refresh timer
                // asks too, but only every 3 s while the dock is away
                self.update_fullscreen();
                stage::foreground(HWND(h as *mut _));
                for d in &mut self.secondary {
                    d.on_foreground(HWND(h as *mut _));
                }
                // A foreground change can precede MINIMIZESTART in this same
                // batch. Don't raise desktop windows over an in-flight overlay.
                self.desktop_pending = is_desktop(HWND(h as *mut _));
                desktop::settle_after_focus(self.dock.hwnd, self.desktop_pending);
                if !self.desktop_pending {
                    self.keep_over_desktop(HWND(h as *mut _));
                }
                if !unsafe { IsIconic(HWND(h as *mut _)) }.as_bool() {
                    let _ = genie::take_hidden(&[HWND(h as *mut _)]);
                }
                self.dock.on_foreground(HWND(h as *mut _));
                if let Some(b) = self.bar.as_mut() {
                    b.on_foreground(HWND(h as *mut _));
                }
                if let Some(g) = self.genie.as_mut() {
                    g.on_foreground_or_moved(HWND(h as *mut _));
                }
            }
            Ev::MoveSizeEnd(h) => {
                self.update_fullscreen();
                stage::moved(HWND(h as *mut _));
                if let Some(g) = self.genie.as_mut() {
                    g.on_foreground_or_moved(HWND(h as *mut _));
                }
            }
            Ev::MinimizeStart(h, tick) => {
                if stage::minimize_event(HWND(h as *mut _), tick) {
                    return true;
                }
                if self.genie.is_some() {
                    let (icon, pour) = self.icon_for(HWND(h as *mut _), None);
                    self.genie.as_mut().unwrap().on_minimize_start(HWND(h as *mut _), icon, pour);
                }
            }
            Ev::Bar(be) => {
                let Some(b) = self.bar.as_mut() else { return true };
                b.auto_hide_dock = self.dock.auto_hide();
                b.dock_hidden = self.dock.cfg.dock_hidden;
                b.effect =
                    fly_settings::EFFECTS.iter().position(|&s| s == self.dock.config().precipitation).unwrap_or(0);
                match b.handle(be) {
                    Some(menubar::BarAct::Quit) => return false,

                    Some(menubar::BarAct::ToggleAutoHide) => {
                        let on = !self.dock.auto_hide();
                        self.dock.set_auto_hide(on);
                    }
                    Some(menubar::BarAct::Fullscreen) => self.update_fullscreen(),

                    Some(menubar::BarAct::Flyout(kind, r)) => self.toggle_flyout(kind, r),
                    Some(menubar::BarAct::Overview) => overview::open(),
                    Some(menubar::BarAct::OpenSettings) => self.open_settings(),
                    None => {}
                }
            }
            Ev::Fly(h, fe) if self.win.as_ref().is_some_and(|w| w.hwnd.0 as isize == h) => {
                // the Settings window: only its red light (or Esc) ends it
                if let Some(cmd) = self.win.as_mut().and_then(|w| w.handle(fe)) {
                    if matches!(cmd, flyout::Cmd::Close) {
                        if let Some(mut w) = self.win.take() {
                            w.close();
                        }
                    }
                }
            }
            Ev::Fly(h, fe) => {
                if let Some(cmd) = self.fly.as_mut().filter(|f| f.hwnd.0 as isize == h).and_then(|f| f.handle(fe)) {
                    if !matches!(cmd, flyout::Cmd::Manage(..) | flyout::Cmd::Pin(_)) {
                        self.close_flyout();
                    }
                    match cmd {
                        flyout::Cmd::Launch(t) => {
                            let mon = display::cursor_work_area().0;
                            let point = windows::Win32::Foundation::POINT {
                                x: (mon.left + mon.right) / 2,
                                y: (mon.top + mon.bottom) / 2,
                            };
                            let id = display::at_point(point).id;
                            self.secondary
                                .iter_mut()
                                .find(|d| d.display.id == id)
                                .unwrap_or(&mut self.dock)
                                .library_start(&t);
                            shell::launch(&t);
                        }
                        flyout::Cmd::Overview => overview::open(),
                        flyout::Cmd::Stage => {
                            return self.on_settings(fly_settings::Change::Set(
                                fly_settings::Key::Stage,
                                if stage::enabled() { 0. } else { 1. },
                                true,
                            ))
                        }
                        flyout::Cmd::Pin(t) => {
                            self.dock.pin(&t);
                            self.sync_config(self.dock.hwnd, true);
                        }
                        flyout::Cmd::Manage(t, c, screen) => {
                            let pinned = crate::pins::contains(&self.dock.cfg.pinned, &t);
                            if apps::manage(HWND(h as *mut _), &t, c, pinned, screen) {
                                if pinned {
                                    self.dock.unpin_spec(&t);
                                } else {
                                    self.dock.pin(&t);
                                }
                                self.sync_config(self.dock.hwnd, true);
                            }
                        }
                        flyout::Cmd::Copy(s) => {
                            shell::copy_text(&s);
                        }
                        flyout::Cmd::Settings => self.open_settings(),
                        flyout::Cmd::OpenWifi => {
                            if let Some((_, r)) = self.bar.as_ref().and_then(|b| b.extra_span(menubar::Extra::Wifi)) {
                                self.toggle_flyout(menubar::Extra::Wifi, r);
                            } else if self.dock.cfg.dock_status {
                                let (r, _) = display::cursor_work_area();
                                self.panel_at(menubar::Extra::Wifi, 0, Some(r.bottom));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ev::Quick(h, m, w) => dock::quick::event(h, m, w),
            Ev::Settings(ch) => return self.on_settings(ch),
            Ev::OverviewPick(h, pid) => {
                if shell::window_pid(h) == pid && !stage::activate_parked(h) {
                    if unsafe { IsIconic(h) }.as_bool() {
                        let (icon, pour) = self.icon_for(h, None);
                        if let Some(g) = self.genie.as_mut() {
                            g.restore(h, vec![h], icon, pour);
                        } else {
                            genie::restore_async(h, vec![h]);
                        }
                    } else {
                        shell::activate(h);
                    }
                }
            }
            Ev::DesktopMenu(x, y) => {
                self.close_flyout();
                let (_, dpi) = display::cursor_work_area();
                use menu::Entry;
                let entries = [
                    Entry::named("桌面概览"),
                    Entry::named("应用程序"),
                    Entry::named("搜索").gesture("Alt+Space"),
                    Entry::Sep,
                    Entry::named("编辑小组件…"),
                    Entry::named("通知中心").gesture("Ctrl+Alt+N"),
                    Entry::Sep,
                    Entry::named("程序坞设置…"),
                ];
                match menu::popup(self.dock.hwnd, &entries, menu::Anchor::Point(x, y), dpi) {
                    Some(0) => overview::open(),
                    Some(1) => self.open_launchpad(),
                    Some(2) => self.open_spotlight(),
                    Some(4) => self.open_widget_editor(0),
                    Some(5) => push(Ev::Notices),
                    Some(7) => self.open_settings(),
                    _ => {}
                }
            }
            Ev::Spotlight => self.open_spotlight(),
            Ev::WinApps => {
                let fullscreen = self.dock.cfg.win_fullscreen;
                let open = self.fly.as_ref().is_some_and(|f| f.kind == menubar::Extra::Launchpad);
                self.close_flyout();
                if !open {
                    let dpi = self.dock.dpi;
                    let content = self.apps_style(fullscreen);
                    self.fly = flyout::Flyout::open(menubar::Extra::Launchpad, content, 0, (80. * dpi) as i32, dpi);
                }
            }
            Ev::Notices => {
                let right = unsafe { GetSystemMetrics(SM_CXSCREEN) } - 10;
                if self.bar.is_some() {
                    self.toggle_flyout(menubar::Extra::Notifications, right);
                } else {
                    let same = self.fly.as_ref().is_some_and(|f| f.kind == menubar::Extra::Notifications);
                    self.close_flyout();
                    if !same {
                        self.fly = flyout::Flyout::open(
                            menubar::Extra::Notifications,
                            Box::new(badges::Center::new()),
                            right,
                            8,
                            self.dock.dpi,
                        );
                    }
                }
            }
            Ev::StageTap(x, y, down) => stage::tap(POINT { x, y }, down),
            Ev::Genie(ge) => {
                if let genie::GenieEv::Down(x, y) = &ge {
                    stage::tap(POINT { x: *x, y: *y }, true);
                }
                if let Some(g) = self.genie.as_mut() {
                    g.handle(ge);
                }
            }
        }
        self.sync_config(self.dock.hwnd, true);
        true
    }
}
