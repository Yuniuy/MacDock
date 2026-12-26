# MacDock · V49.8 轮盘分支本地测试版（Windows x64）

本次基于正在使用的轮盘版源码快照 b07e7ab，保留侧键、轮盘编辑器、已有设置和更新器。没有新增运行时、常驻进程或定时扫描。未签名，未发布。遇到系统拦截请停止，不要关闭安全防护。

## 体验与回退

完整解压到新目录，保留 fonts。正常退出旧版，备份 %APPDATA%\MacDock-Preview-V2\config.json，再运行新目录的 macdock.exe。两个版本共用配置，勿双开。验收期间不必修改开机自启。回退时退出测试版，按需还原配置备份，打开原来的 macdock.exe。
设置 → 桌面 → 快捷应用轮盘，可选侧键或组合键。按住划动，松开选择，回中心或 Esc 取消。排列应用支持拖动换位、右键移除。轮盘与台前调度互斥，验收台前调度后记得切回轮盘。

## 变更与人工验收

- [ ] 设置 → 程序坞 → 标题右侧导入 Windows 任务栏固定应用。按任务栏顺序追加可识别的快捷方式和商店应用，保留原固定顺序。重复导入新增数应为 0。对照 Windows 任务栏，确认固定列表没变。Explorer 内部格式可能随系统变化，无法识别的项会跳过。
- [ ] 把桌面或资源管理器里的 .exe、指向应用的 .lnk 拖到固定区，检查让位和插入标记。按 Esc 或离开后恢复，松开后重启核对顺序。另试普通文档投递、混合文件、内部排序、用临时文件测试回收站。
- [ ] 设置 → 菜单栏 → 打开“关闭菜单栏后，在程序坞右侧显示系统状态”，关闭菜单栏并重启 MacDock。仅底部程序坞生效，默认关。宽屏依次点日期时间、通知、后台托盘、网络、电池、控制中心。紧凑时点时间打开入口菜单。可用空间不足 88 个逻辑像素时隐藏。检查副屏弹窗位置及 100%、125%、150%、200% 缩放。恢复顶部菜单栏后不应重复显示。
- [ ] 设置 → 程序坞快捷项。独立切换显示桌面、窗口概览、截屏、锁定，确认即时收放、空位回收、隐藏后快捷键仍可用。空间允许时悬停展开额外按钮。
- [ ] 设置 → 通用 → Windows 键。依次选择开始菜单、启动台、Spotlight。分别试左右 Win 单击、长按、Win+D/E/R 和 Alt+Space。旧用户原选择保留。
- [ ] 设置 → 桌面 → 台前调度。快速点选、反向切换、缩略图重排中点击。动画从上一帧位置接续，按可见位置和窗口身份命中。检查最大化及普通窗口的大小、位置、焦点、闪黑、重影，双屏不同刷新率也要试。
- [ ] 切换中英文，确认设置可读。用原轮盘切换窗口、编辑槽位，重启检查保持。以上手工项仍需验收。

## 验证记录

默认离线测试 297 通过，0 失败，90 项默认跳过。另跑了部分交互测试。实机只读识别 3 个任务栏固定项，内存列表再次导入新增 0。原生渲染测试用预设指针位置生成 Preview 中的图片，拖入前和取消后的 PNG 哈希一致。没有模拟真人操作资源管理器。
Windows 优化构建的独立台前调度测试进程，7 个临时窗口，单次对照。空闲为消息等待 10 秒，悬停为连续推进 40 帧，CPU 为进程累计时间，内存为工作集采样。

| 项目 | 轮盘基线 | 台前调度改动后 |
|---|---:|---:|
| 空闲 CPU / 工作集 | 0 ms / 18.93 MiB | 0 ms / 15.02 MiB |
| 40 帧 CPU / 工作集 | 109.375 ms / 21.35 MiB | 125 ms / 17.60 MiB |
| 40 帧墙钟耗时 | 122.6 ms | 154.7 ms |
| 80 次切换 | 1.282 s | 1.261 s |

两版均完成 25 次重开及反向切换。空闲 CPU 未测得增量受计时精度限制。悬停 CPU 样本上升，尚不能认定性能提升。这里没有测量完整桌面的长期占用或实际帧率。

## 待确认的亮度问题

额外的强制黑帧测试未通过。普通测试窗口连续四次最低读数 224–226，原断言要求大于 240。无注入时也读到 225。再做三次相邻白块对照，每次注入 3 帧，注入区比白块暗的最大差值分别为 0、0、7（满值 255）。样本更接近整体亮度变化，暂不能认定黑帧泄漏或排除肉眼可见的闪动。工具窗口对照没有触发恢复流程，不计入有效样本。未改断言，需在退出旧版后结合真实应用复测。

## Quick start

Extract the entire folder, exit the previous Dock, back up the shared preview config and run macdock.exe. This unsigned local preview includes Quick Switcher. Settings → Dock imports pinned Windows apps. Drag app shortcuts or executables into the pinned area. Under Menu Bar, opt in to Dock status, disable the menu bar and restart the app. Dock shortcuts controls the four right-side actions. General → Windows key selects Start, Launchpad or Spotlight. Stage Manager and Quick Switcher remain mutually exclusive. Exit the preview and reopen the old build to roll back. Do not disable Windows security.
