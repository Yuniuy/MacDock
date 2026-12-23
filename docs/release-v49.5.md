# MacDock V49.5 · Windows 11 x64 · Portable / 便携版

## Upgrade

Quit the previous MacDock, extract the complete ZIP to a new folder and run **macdock.exe**. Keep the fonts folder beside it. MacDock reuses your local settings. No Windows restart is needed. If you use launch at login, check that it points to the new folder.

## Window management

Stage is off by default. Enable it from Control Center or Settings → Desktop. It groups eligible windows by application on each display and minimizes other groups immediately. Switching focus or choosing an app in the Dock restores its group and saved window placement. The switch persists across restarts. Groups and layouts last for the current session.

Hover at the middle of the left edge for compact previews. Scroll on a landscape screen to expand the arc. The sidebar hides when the pointer leaves and stays out of full-screen apps. Click blank wallpaper to put the active group away, then click again to bring it back. Dragging and clicks on desktop icons are excluded. Shift-click another group to combine windows. Right-click a multi-window group to split off its front window. Disable Stage to restore windows it minimized.

## Settings and fixes

- Separated Dock behavior, items and animation. Hover previews work independently of the Alt+Tab switcher. Disabling launch bounce stops the current arc without cancelling attention alerts.
- The Windows-key search action now has its own message ID, separate from desktop overview. The settings panel reports Alt+Space registration conflicts.
- Added direct access to overview and notifications. Widget editing follows the running widget state. Menu bar and Dock changes sync with the open settings window.
- The AI usage button remains accessible before data arrives. Claude Code login status and wireless battery availability are clearer. AI tracking and online quota lookup remain opt-in.

## Verification

All 27 switches were toggled in the running Windows app using a separate settings copy. The automated suite passed 263 tests. Windows-key routing was checked via the hook message, without a physical keypress. No compatible wireless battery device or signed-in Claude Code account was available for live readings.

## 升级方法

先退出旧版 MacDock，将 ZIP 完整解压到新文件夹，保留 fonts 文件夹，双击 **macdock.exe**。已有本机设置会继续使用，无需重启 Windows。若已启用开机启动，请确认启动路径指向新版。

## 窗口管理

台前调度默认关闭。可在控制中心或「设置 → 桌面」开启。开启后立即按屏幕和应用分组，收起其他可管理窗口。切换焦点或从程序坞选择应用时恢复对应窗口组和位置。开关状态会保存，窗口组和布局仅在本次运行中保留。

鼠标移到屏幕左边缘中部查看紧凑预览。横屏滚轮展开弧形浏览，移开自动收起，全屏时隐藏。单击空白墙纸收起当前屏幕的前台组，再点一次恢复。拖动和点击桌面图标不触发收起。按住 Shift 单击另一组合并窗口，右击多窗口组拆出最前面的窗口。关闭台前调度可恢复由它收起的窗口。

## 设置和修复

- 程序坞行为、项目、动画分区显示。悬停预览不再依赖 Alt+Tab。关闭启动弹跳后立即停止当前弹跳，保留应用提醒。
- Windows 键搜索与桌面概览使用独立消息编号，修复误开概览。设置中启用 Alt+Space 失败时提示快捷键冲突。
- 桌面页增加概览与通知中心入口，小组件编辑按钮跟随实际启用状态。菜单栏和程序坞的更改同步到已打开的设置窗口。
- 暂无数据时仍可打开 AI 用量面板。补充 Claude Code 未登录提示以及无线设备电量的显示条件。AI 统计和联网额度查询仍需主动开启。

## 验证范围

在 Windows 上用独立配置副本逐一切换了 27 个开关，自动化测试通过 263 项。Windows 键验证覆盖钩子消息到搜索面板的路径，未实按物理键。本机没有可读取电量的兼容无线设备或已登录的 Claude Code 账号，未验证这两项的真实读数。
