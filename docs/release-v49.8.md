# MacDock V49.8 · Quick Switcher & a more flexible Dock / 快捷应用轮盘与程序坞升级

**Windows x64 · [Download portable ZIP](https://github.com/Yuniuy/MacDock/releases/download/v49.8/MacDock-V49.8-Windows-x64.zip)** · 中文说明见下方

## What's new

- **Quick Switcher** — In Settings → Desktop, choose a mouse side button or keyboard shortcut. Hold it, point toward one of eight slots and release to switch or launch. Return to the center or press Esc to cancel. Drag to swap slots in the editor. Quick Switcher and Stage Manager are mutually exclusive.
- **Make the Dock fit** — Place it on the left, bottom or right. Adjust the size from 16 to 128 logical pixels, subject to available space. Bottom spacing is adjustable from 0 to 24. Hide the Dock when a window is maximized on its display, or hide it completely. Run `macdock.exe --settings` to get back to Settings if both bars are hidden.
- **Bring your apps along** — Append supported Windows taskbar pins without changing the taskbar. Drop an app shortcut or executable onto the Dock to pin it at the insertion mark. Ordinary files still go to apps or Trash.
- **Fewer trips to the top** — With the menu bar off, optionally show system controls and the system menu beside the Dock clock. Choose which shortcuts appear on the right. Assign a single Win tap to Start, Launchpad or Spotlight.
- **Sound and power** — Scroll over the Dock or Control Center icon to adjust volume. Open Sound for output and microphone controls. View PC and supported Bluetooth battery readings together.
- **Appearance** — Choose an Apple or Windows menu icon and five glass presets with fine controls. The optional GitHub Star invitation uses local counters and appears at most once.

## Fixes

- Keep the Apps list open when pinning several apps from its context menu. Preserve the search, category and scroll position.
- Improve rapid Alt+Tab handling, interrupted Stage Manager transitions, thumbnail hit areas and restoration of maximized windows.
- Refresh side Dock glass after work-area changes and reposition overlapping widgets. Improve icon recovery for missing shortcuts in Quick Switcher.
- Separate playback buttons from the expanded music progress bar, including QQ Music. Add edit, copy and confirmed clear actions to Notes.
- Bound memory use when scanning very long AI usage records. Reduce unnecessary window animation buffer allocations.

## Install and compatibility

Use Settings → General → Check for updates, or quit MacDock, extract the complete ZIP to a new folder and run `macdock.exe`. Keep the fonts folder. Back up %APPDATA%\MacDock-Preview-V2 before upgrading. Local builds already labeled v49.8 need a manual install. This version prepares the updater for future stable 1.x releases.

Windows 11 x64 is the primary target. Windows 10 22H2 x64 fallback paths are included but have not been validated on a Windows 10 device. This build is unsigned. Smart App Control may block it. Keep protection enabled and wait for a trusted build if blocked. SHA-256 verifies the download, not the publisher.

---

## 中文更新说明

- **快捷应用轮盘** — 在「设置 → 桌面」选择鼠标侧键或快捷键。按住后向八个方向之一移动，松开即可切换或启动应用。回到中心或按 Esc 取消。在编辑器中可添加、移除应用和拖动换位。轮盘与台前调度互斥。
- **程序坞布局** — 支持左侧、底部、右侧停靠。尺寸可在 16–128 逻辑像素间调节，空间不足时自动适配。底部间距可调 0–24，默认 5。新增「窗口最大化时自动隐藏程序坞」，移到边缘可临时唤出。选择「完全隐藏程序坞」后，触边也不会唤出。两栏都隐藏时可运行 `macdock.exe --settings` 进入设置。
- **应用固定** — 从设置导入 Windows 任务栏中能识别的固定应用，保留已有排列，不修改系统任务栏。将快捷方式或 EXE 拖到程序坞，图标让开后松手固定。普通文件仍可投递给应用或回收站。
- **系统入口** — 关闭顶部菜单栏后，可选在底部显示状态区，从时钟旁的系统菜单使用关机等功能。右侧快捷按钮可单独开关。单按 Win 可选择开始菜单、启动台或 Spotlight。
- **控制中心** — 悬停程序坞或控制中心图标时滚轮调音量。声音面板支持切换输出和调节麦克风，电量面板汇总本机及支持上报电量的蓝牙设备。
- **外观** — 左上角可选苹果或 Windows 图标。液态玻璃提供五种预设及细调。GitHub Star 提醒仅在本地计数，最多显示一次。

## 问题修复

- 应用列表右键固定后保持打开，保留搜索、分类和滚动位置，方便连续添加。
- 改进快速 Alt+Tab 的按键接管、台前调度连续切换与缩略图点击位置，减少最大化窗口恢复时的异常。
- 侧边程序坞在工作区变化后刷新玻璃背景，调整小组件避让。轮盘遇到失效快捷方式时尝试找回应用原图标。
- 修正 QQ 音乐等播放器展开时进度条与播放按钮重叠。便签支持编辑、复制全文和确认清空。
- 分块读取超长 AI 用量日志，减少瞬时内存分配。按窗口实际需求分配动画缓冲区。

## 更新与兼容性

在「设置 → 通用 → 立即检查更新」升级。也可以先退出旧版，将 ZIP 完整解压到新文件夹，保留 fonts，运行 macdock.exe。建议先备份 %APPDATA%\MacDock-Preview-V2。已经使用同版本号测试版的用户请手动安装。本版已为后续 1.x 正式版更新做好版本比较适配。

主要支持 Windows 11 x64。包含 Windows 10 22H2 x64 兼容处理，尚未在 Windows 10 实机验收。此版本未签名，智能应用控制可能阻止启动。遇到拦截请保持系统防护开启，等待可信签名版。SHA-256 只能校验下载文件，不能验证发布者身份。
