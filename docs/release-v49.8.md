# MacDock V49.8 · Local release candidate / 本地候选版

**Testing only. No public release.** The UNSIGNED-LOCAL archive is unsigned and may be blocked by Windows. Keep protections on. [Code signing policy](https://github.com/Yuniuy/MacDock/blob/codex/v49.2/docs/code-signing.md)

- Control Center brings together audio output, microphone level and device batteries. Available controls depend on the device. Scrolling on the Dock or Control Center icon adjusts volume.
- Fixed the playback progress bar overlapping the play/pause button in the expanded Dock music card, as reported with QQ Music. The fix applies to all players that provide track duration.
- Resize the Dock from 16 to 128 logical pixels subject to available space. Completely hide Dock replaces full-screen edge reveal and preserves the separate auto-hide preference. Run `macdock.exe --settings` to reopen Settings if both bars are off.
- Choose the Windows or Apple menu symbol. Tune five glass presets and their light, blur and refraction. Different surfaces use different effects.
- An inline GitHub invitation can appear once after five starts or 72 hours. Counters stay on the PC. No automatic starring.
- AI usage scans now process long log records in bounded chunks. Large Codex compaction records no longer need a single large allocation. Extremely large records that still exceed 256 KiB after compaction may be omitted from usage statistics.
- Window animations allocate space for each window’s actual shadow while retaining 4× MSAA.
- Windows 10 22H2 x64 uses wallpaper and panel snapshots. When the shell cannot expose desktop thumbnails, use Task View in Overview for native desktop management. Testing on Windows 10 hardware or a VM and sustained measurements are still pending.
- Preserve existing configuration and back it up before testing. Quit the running version, extract the whole ZIP into a different folder and start the new executable. To roll back, quit the candidate and reopen the prior copy. Do not replace an installed copy during testing.

## 简体中文

**仅供测评，未公开发布。** 标有 UNSIGNED-LOCAL 的压缩包未签名，Windows 可能拦截。请保持安全防护开启。[签名政策](https://github.com/Yuniuy/MacDock/blob/codex/v49.2/docs/code-signing.md)

- 控制中心集中显示音频输出、麦克风电平和设备电量，具体可用项取决于硬件。悬停在程序坞或控制中心图标上滚动可调系统音量。
- 修复 QQ 音乐用户反馈的程序坞音乐卡片展开后进度条与播放／暂停按钮重叠的问题。所有提供歌曲时长的播放器共用此修复。
- 程序坞尺寸可设 16～128 逻辑像素，实际大小受屏幕空间限制。「完全隐藏」取代全屏边缘唤出，保留自动隐藏偏好。双栏都关闭时可运行 `macdock.exe --settings`。
- 左上角可切换苹果和 Windows 图标。五种玻璃预设支持光效、模糊和折射等调节，各界面使用的效果不同。
- 启动满五次或累计使用满 72 小时后，控制中心最多提示一次 GitHub Star。计数仅保存在本地，不自动点星。
- AI 用量统计改为分块读取，避免 Codex 压缩对话时产生的超长记录推高内存。剔除超长正文后仍超过 256 KiB 的异常记录可能不计入用量。
- 窗口动画按每个窗口实际阴影范围分配缓冲，保留四倍多重采样抗锯齿。
- Windows 10 22H2 x64 使用壁纸和面板快照。系统无法提供多桌面缩略图时，概览中可打开 Windows 任务视图管理桌面。仍需 Win10 实机或虚拟机验收及新版长期占用测评。
- 测评前备份现有配置。退出原版，将整个压缩包解压到独立目录并运行。回退时退出候选版，重新打开原版。保留旧目录。
