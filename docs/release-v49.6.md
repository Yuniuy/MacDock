# MacDock V49.6 · Windows 11 x64 · Portable / 便携版

[Download ZIP / 下载便携版](https://github.com/Yuniuy/MacDock/releases/download/v49.6/MacDock-V49.6-Windows-x64.zip) · [SHA-256](https://github.com/Yuniuy/MacDock/releases/download/v49.6/SHA256SUMS.txt) · [Compare with V49.5 / 查看代码变化](https://github.com/Yuniuy/MacDock/compare/v49.5...v49.6)

## English

### A sidebar that makes room for your windows

Open **Settings → Desktop**, enable **Stage Manager**, then turn on **Show recent apps on the left**. Both switches default to off on a fresh install. Stage Manager groups eligible windows by app on each display and minimizes other groups.

- The sidebar stays visible when there is room. When a window overlaps it or is maximized, move to the middle of the left edge to bring it back. Full-screen apps hide it on their display.
- Scroll on a landscape display to expand the previews into an arc. Move away to fold them back. Scroll again during the return to resume browsing. Portrait displays keep the compact layout.

### Smoother window switching

- Selecting a preview moves the remaining cards and their app icons into place. Click targets follow moving cards. A second switch starts from the current positions.
- Switching from the sidebar or Dock keeps the selected window minimized until its preview reaches the saved position. This reduces the double image that occurred when the real window appeared underneath the animation.
- The outgoing window stays visible briefly as the animation starts. During the handoff, MacDock avoids a duplicate restore request and gives the incoming app time to redraw. When available, a temporary in-memory copy of the destination area masks blank frames. It is discarded after the transition and never written to disk.
- Restoring a group from empty wallpaper also waits for the preview to arrive before showing the windows.

### Settings and upgrade

The redesigned Settings window groups related controls, shows a Dock preview and makes the full switch row clickable. The sidebar setting takes effect immediately.

Quit the old version, extract the entire ZIP to a new folder and run **macdock.exe**. Keep **fonts** beside it. Local settings carry over. Check the launch-at-login path if enabled. Window groups last only for the current session.

### Verification and limits

264 automated tests passed. Separate Windows tests covered 80 group switches, 25 reopen cycles, clicks during reordering and a simulated blank-frame redraw. The sampled area stayed white through four forced black frames. Apps that restrict previews or redraw slowly may still flicker. The temporary frame is skipped for areas above 4,194,304 pixels.

---

## 简体中文

### 左侧栏按可用空间自动显示

打开**设置 → 桌面**，先开启**台前调度**，再开启**在左侧显示最近使用的应用**。全新安装时两项默认关闭。开启台前调度后，程序会在每块屏幕上按应用分组，并最小化其他可管理的窗口组。

- 左侧空间足够时，缩略图保持可见。前台窗口挡住侧栏或最大化时，侧栏退到边缘，鼠标移到屏幕左边缘中部即可唤出。全屏时在对应屏幕隐藏。
- 横屏下滚动滚轮展开弧形预览，移开鼠标平滑收回。收回途中再次滚动，可以接着浏览。竖屏保留紧凑布局。

### 窗口切换和闪屏修复

- 点击缩略图后，其余卡片和应用图标依次滑动补位，点击区域跟随卡片移动。连续切换时，动画从当前位置衔接。
- 从侧栏或 Dock 切换时，预览到达保存的位置后才恢复真实窗口，减少桌面先出现完整窗口、动画又飞过来覆盖一次的重影。
- 起步时短暂保留旧窗口，落位时避免重复请求恢复。新窗口重绘期间，程序会在条件允许时用内存中的最后一帧遮住短暂空白，随后淡出并释放，不写入磁盘。
- 单击空白墙纸恢复窗口组时，也会等预览落位后再显示真实窗口。

### 设置与升级

新版设置窗口将相关开关分组，增加程序坞预览，点击开关所在整行即可切换。侧栏设置即时生效。

退出旧版，将 ZIP 完整解压到新文件夹，保留同目录的 **fonts** 文件夹，双击 **macdock.exe**。已有本机设置会继续使用。若启用了登录时启动，请核对启动路径。窗口分组仅在本次运行中保留。

### 验证和限制

264 项自动化测试通过。另在 Windows 上测试了 80 次窗口组切换、25 次侧栏重开、移动中点击和模拟重绘。测试窗口连续制造 4 帧黑色时，屏幕采样区仍保持白色。限制预览或重绘较慢的应用仍可能闪烁。为控制内存开销，落位区域超过 4,194,304 像素时会跳过临时画面保护。
