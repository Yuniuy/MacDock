# MacDock V49.4 · Windows 11 x64

[English](#english) · [简体中文](#简体中文) · [Download ZIP / 下载便携版](https://github.com/Yuniuy/MacDock/releases/download/v49.4/MacDock-V49.4-Windows-x64.zip)

## English

This release rolls up the changes since V49.2.4. Try the new **Stage** preview, pick a music player for the entire desktop, and switch between apps without the glass repeatedly sharpening and blurring.

### Stage preview

- Open **Control Center → Stage**. Pause at the middle of the left screen edge or click the thin strip. Stage is off by default.
- On landscape displays, up to five live window previews follow an arc. Scroll to bring a window forward without activating it. Click to switch. Portrait displays keep the compact list.
- Each landscape preview uses one continuous surface. Perspective is applied to the whole window, avoiding the broken text and stepped horizontal lines caused by independently scaled strips in earlier previews. Rounded corners are clipped before projection so the bottom of a small window stays visible. The app icon draws in front.
- The first selection minimizes other eligible windows on that display. Shift-click another group or drag it out of the rail to combine it with the current group. Click the active group again to cycle windows. Right-click a group to split off its front window.
- Turn Stage off to restore windows it minimized. Groups are temporary. Stage pauses on a display with a full-screen app. It generally leaves manually minimized windows, dialogs and always-on-top windows alone.
- Perspective uses an undocumented Windows compositor interface. Flat previews are available as a fallback if setup fails. Appearance and availability can vary by Windows build, driver and source application.

### Music and playback controls

- Right-click the left media area and pick a player or **Choose Player Automatically**. The dock, Control Center and music widget share the selection until MacDock exits. Automatic selection prioritizes music apps and filters common browsers so a video is less likely to take over.
- The player list recognizes NetEase Cloud Music, QQ Music, Kugou, Kuwo, Spotify, Apple Music and others. Players must expose a Windows media session. Recognition does not guarantee that every version supplies artwork, a timeline or every playback action.
- Brief gaps in metadata during track changes now keep the last usable track visible. Empty updates have a time limit so stale information can clear. Requests that stop responding during player shutdown have timeouts.
- Hover over the title to expand controls when there is room. Crossing the old hover boundary or briefly magnifying an adjacent icon should no longer collapse the player or drop the media subscription. The progress display depends on real timeline data.
- The heart control remains specific to NetEase Cloud Music. It toggles the signed-in account's Like state and requires the matching global shortcut. See the [English guide](https://github.com/Yuniuy/MacDock/blob/v49.4/docs/quick-start.en.txt).

### Glass, widgets and resource use

- The dock prioritizes the first frame after a focus change and keeps the last complete image while waiting. Inaccessible windows no longer leave stale captures indefinitely.
- Opening and live panel frames use a consistent blur pass. Background Apps covers extra rows when tray icons arrive late, reducing flashes of sharp content.
- Desktop widgets resample after wallpaper changes, including during the Explorer transition. Repeated notifications are combined. Dropping a widget refreshes the glass at its final position.
- Idle glass capture and Genie animation devices are released sooner. Stage releases its thumbnail handles and working surfaces when the rail closes. No permanent background helper is required for scrolling.

### Language and recent apps

- **Close Current Window…**, its confirmation prompt and delivery error now follow the dock language. The action still requests a normal close of one window and does not force-terminate the process.
- IconTool follows the Windows display language. The interface, file pickers, accessibility labels and validation messages use Simplified Chinese or English. The new music picker also has English labels.
- MacDock's own hash-suffixed Rust test executables are filtered from running apps and recent entries. This only targets MacDock test names, leaving other similarly named apps alone.

### Upgrade and validation

Quit the previous dock normally, extract the complete ZIP to a new folder, keep the fonts folder alongside macdock.exe and launch it. The existing settings folder is reused. Back it up first if you want a rollback copy. The Windows taskbar is hidden by default while MacDock runs. Use **Quit Dock** to restore it.

257 automated tests passed, 78 were skipped. A separate Windows test used seven test windows, five projected previews, simulated wheel navigation, 80 switches and 25 reopen cycles. These checks do not establish a memory ceiling, long-term stability or compatibility with every player and graphics driver.

## 简体中文

本版汇总了 V49.2.4 以来的改动。可以在控制中心体验台前调度，也可以指定整套桌面控制哪一个播放器。

### 台前调度预览

- 默认关闭。打开 **控制中心 → 台前调度**，鼠标移到屏幕左边缘中部稍停，或单击细线展开。
- 横屏最多同时显示五组实时窗口。滚轮上下浏览时，窗口会沿弧线向中央放大，前台应用保持不变，单击才切换。竖屏保留紧凑列表。
- 横屏改用整张窗口做透视，修复早期预览版逐条拼接导致的横线错位和文字断裂。圆角在投影前裁剪，避免小窗口下半部被截掉。应用图标独立绘制在最前层。
- 首次点选会最小化该屏其他可管理窗口。按住 Shift 单击另一组，或将其拖出侧栏，可与当前组合并。再次单击当前组轮换窗口，右键可拆出首个窗口。
- 关闭台前调度会恢复由它收起的窗口。分组仅在本次使用中有效。全屏应用所在屏幕暂停调度，原本手动最小化的窗口、对话框和置顶窗口通常不参与。
- 透视使用 Windows 未公开的合成接口，初始化失败时可回退到平面预览。不同 Windows 版本、驱动及应用的显示效果可能有差异。

### 音乐与播放控制

- 右键程序坞左侧音乐区，可指定播放器或选择「自动选择音乐播放器」。程序坞、控制中心和音乐小组件共用选择，退出程序后重置。自动模式优先音乐软件，过滤常见浏览器，减少网页视频抢占。
- 增加对网易云音乐、QQ 音乐、酷狗、酷我、Spotify、Apple Music 等播放器的识别。需要播放器提供 Windows 系统媒体会话。封面、进度和可用按钮取决于客户端，未逐一验证所有版本。
- 修复切歌期间歌曲信息短暂消失、跳到后台暂停歌曲的问题。短暂空数据会保留最近一次有效信息，连续空回调不会无限延长等待。播放器退出时增加超时处理。
- 悬停歌名可展开播放器，空间不足时保留紧凑模式。修复移过原悬停边界时反复收起，以及相邻图标放大时媒体订阅中断的问题。进度以播放器实际提供的时间轴为准。
- 红心仅适用于网易云音乐，会切换当前账号的喜欢状态，需要配好全局快捷键。详见[中文上手指南](https://github.com/Yuniuy/MacDock/blob/v49.4/docs/quick-start.zh-CN.txt)。

### 玻璃、小组件与资源释放

- 切换焦点后优先处理新窗口首帧，等待期间保留上一张完整玻璃背景。遇到无法抓取的窗口会清理旧画面，减少残影。
- 统一面板刚打开时与实时刷新时的模糊处理，减少忽清忽糊。后台应用图标延迟加载导致面板新增一行时，补齐该区域的背景。
- 更换壁纸后，小组件会在系统过渡期间分次更新，并合并重复通知。拖动结束后按最终位置重新采样，静止时无需持续轮询壁纸。
- 玻璃抓取和最小化动画的图形设备在闲置后更早释放。侧栏收起时释放缩略图和绘制缓冲区，滚轮浏览无需额外常驻进程。

### 语言与最近使用

- 「关闭当前窗口…」、二次确认和投递失败提示跟随程序坞语言。仍然只请求正常关闭指定窗口，不会强制结束进程。
- IconTool 根据 Windows 显示语言自动选择简体中文或英文，覆盖按钮、文件选择、辅助功能标签和图片校验提示。新播放器选择菜单也补齐英文。
- 修复 MacDock 自身带哈希后缀的 Rust 测试程序出现在运行列表和最近使用里的问题。过滤限定于本项目测试程序的命名格式。

### 升级与验证

正常退出旧版，将整个 ZIP 解压到新文件夹，保留同目录的 fonts 文件夹，双击 macdock.exe。新版沿用已有配置，建议升级前备份。运行期间默认隐藏 Windows 任务栏，通过「退出程序坞」恢复。

常规测试通过 257 项，跳过 78 项。另用七个测试窗口在 Windows 上验证了五组透视预览、模拟滚轮往返、连续切换 80 次和重新展开 25 次。测试不能保证固定内存上限、长期稳定性或所有播放器和显卡驱动的兼容性。
