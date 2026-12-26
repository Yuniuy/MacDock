[English](README.md) | **简体中文**

# MacDock · Windows 11 桌面程序坞

![Windows 11](https://img.shields.io/badge/Windows-11%20x64-0078D4?logo=windows11&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-Native-CE422B?logo=rust&logoColor=white)
![Direct3D 11](https://img.shields.io/badge/UI-Win32%20%2B%20Direct3D%2011-6E4FB8)
[![Release](https://img.shields.io/github/v/release/Yuniuy/MacDock?label=Release&color=0A84FF)](https://github.com/Yuniuy/MacDock/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-34C759)](LICENSE)

把鼠标沿着程序坞扫过去，图标会依次抬起。下雪时，再扫一次就能把玻璃边缘的积雪推开。

**[下载 Windows 11 x64 便携版 · V49.8](https://github.com/Yuniuy/MacDock/releases/download/v49.8/MacDock-V49.8-Windows-x64.zip)**　·　[版本说明与校验值](https://github.com/Yuniuy/MacDock/releases/tag/v49.8)　·　[中文使用说明](docs/quick-start.zh-CN.txt)　·　[问题反馈 (Issues)](https://github.com/Yuniuy/MacDock/issues)

下载上面的 ZIP，右键选择「全部解压」，保留 `fonts` 文件夹，双击 **`macdock.exe`**。GitHub 绿色 Code 按钮下载的是源代码。想单独调某个应用的大小或换图，双击包里的 **`IconTool.exe`**。

如果用着顺手，欢迎点一下右上角的 **⭐ Star** 收藏仓库，方便后续回来获取新版本；遇到问题或有功能建议，欢迎直接提 [Issue](https://github.com/Yuniuy/MacDock/issues)。

> 首次启动默认隐藏 Windows 任务栏。想恢复时，点左上角菜单里的「退出程序坞」。AI 用量统计默认关闭。程序会在本机缓存部分窗口画面，详见下方的[数据说明](#本机数据与联网)。

<p align="center"><img src="docs/cover.png" alt="MacDock · Windows 桌面，从未如此优雅" width="600"></p>

### Windows 11 智能应用控制与签名

公开版 **v49.8** 的 `macdock.exe`、`IconTool.exe` 和两份随包 PowerShell 脚本均未签名。智能应用控制可能因无法确认可信度而阻止运行。SHA-256 只能核对下载内容，不能证明发布者身份。若 Windows 阻止运行，请保留系统防护、暂停使用被拦截的文件，记录提示原文、文件名、版本和哈希。若报告威胁，请在保护历史记录核对检测名称，勿恢复或放行。等待经验证的签名版本。反馈前遮盖用户名和路径。

[签名政策与排查步骤](docs/code-signing.md) · [微软智能应用控制说明](https://support.microsoft.com/en-us/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions)

## V49.8 更新

在「设置 → 桌面」开启快捷应用轮盘。按住侧键，向目标应用移动后松开即可切换，按 Esc 取消。轮盘与台前调度互斥。

程序坞支持左右停靠、拖入固定、任务栏导入、底部间距和最大化自动隐藏。关闭顶部菜单栏后可启用底部状态区。Windows 10 22H2 x64 尚待实机验证。

[完整更新说明与安装方法](docs/release-v49.8.md)

## V49.7.1 更新

恢复窗口时避免重复发送还原指令，减少最大化窗口恢复后变成小窗口的情况。感谢 @permanlin 反馈 [Chrome 问题 #2](https://github.com/Yuniuy/MacDock/issues/2)。

打开「设置 → 通用 → 立即检查更新」。自动检查默认关闭。开启后，MacDock 在启动约一分钟后及此后每六小时向 GitHub 查询正式版本。点击「查看更新」阅读说明，选择「下载更新」，通过 SHA-256 校验后再点击「安装并重启」。

[更新说明与升级方式](docs/release-v49.7.1.md)

## V49.6 更新

- 打开「设置 → 桌面」，开启「台前调度」后，打开「在左侧显示最近使用的应用」。空间足够时侧栏常驻，窗口挡住时退到屏幕边缘，全屏时隐藏。
- 点击缩略图切换窗口组，其余缩略图和应用图标依次滑动补位。选中的窗口等预览落位后再恢复，避免动画背后提前出现第二个窗口。
- 从侧栏切换时，台前调度会在内存中短暂保留窗口区域的最后一帧，等应用重绘时再淡出，减少恢复瞬间的闪烁。这一帧不会写入磁盘。
- 横屏下滚动滚轮展开浏览，移开鼠标平滑收回。收回途中再次滚动，可以接着浏览。
- 新版设置窗口按功能分组，调整程序坞设置时可以实时预览效果。

[完整更新与测试说明](docs/release-v49.6.md)

## V49.4.1 热修复

「关机…」和「重新启动…」确认后直接请求 Windows 执行。若请求失败，程序坞会显示系统错误。[修复说明](docs/release-v49.4.1.md)

## V49.4 更新

- **音乐**　右键左侧音乐区选择本次使用的播放器，悬停展开播放控制。程序坞、控制中心和音乐小组件共用同一个选择。
- **修复**　减少切换焦点和更换壁纸时的玻璃闪变，改善切歌时信息短暂消失的问题，补齐关闭窗口和图标工具的界面翻译。[详细更新说明](docs/release-v49.4.md)

## 项目来源与二次开发声明

本项目由 **Yuniuy** 基于 [GodrezJr2/MacDock 0.8.4](https://github.com/GodrezJr2/MacDock/tree/22c6498d3637e7d3de081573e7df2db1c25d77f4) 二次开发并独立维护。感谢原作者 **Jayson Christopher Lim** 开源 MacDock。本分支保留原作者的版权声明，代码沿用 [MIT 许可证](LICENSE)。

围绕 Windows 11 的日常使用体验，本分支主要做了以下改进。

- 调整程序坞的液态玻璃效果、窗口吸入与回弹动画，优化桌面小组件和雨雪特效。
- 根据图标轮廓和透明留白自动平衡视觉大小，提供独立的图标工具和批量适配脚本。
- 完善中文界面和常用软件适配，支持从程序坞唤回已收进托盘的微信。
- 调整多显示器下的程序坞布局，优化图标缓存与动画渲染。

**V49.8** 是本分支的发布编号，Rust 包版本沿用上游的 0.8.4。本版面向 Windows 11 x64，使用 Rust、Win32 和 Direct3D 11。

欢迎试用、反馈问题和参与改进。如果你转载本项目或制作介绍视频，希望你能附上[本分支的 GitHub 地址](https://github.com/Yuniuy/MacDock)，方便读者找到对应版本。

## 可以先试试

| 想看什么 | 怎么操作 |
| --- | --- |
| 积雪与常雨 | 左上角菜单 → 雨雪特效 → 常雪或常雨。选「随天气」时，降水取决于天气数据。 |
| 窗口回弹 | 点击正在使用的应用图标，窗口吸入时再点一次，就能中途反向展开。 |
| 桌面概览 | 按 `Ctrl + Alt + F3`，从窗口预览中选回应用。右侧的显示桌面按钮可以把窗口暂时移开。 |
| 搜索和换算 | 按 `Alt + Space`，试试输入 `12英寸转厘米`。快捷键被其他软件占用时，点顶部放大镜。 |
| 小组件 | 左上角菜单 → 编辑小组件。右键卡片调整内容，天气组件可设置城市。 |
| 音乐 | 用支持 Windows 系统媒体控制的播放器播放音乐，移到左侧媒体区切歌或暂停。网易云红心依赖全局快捷键，见[使用说明](docs/quick-start.zh-CN.txt)。 |

本版精简了外观设置，图标尺寸、放大倍率和底部间距采用统一预设。

## 某个应用的图标太小，怎么单独调？

默认使用软件原图。MacDock 按图案轮廓和透明留白调整视觉大小，细线图标会比实心方块多占一点空间。自动处理不一定适合所有图案。

1. 打开解压目录里的 **`IconTool.exe`**。从列表选择已固定的应用，或者点「浏览应用」选择 EXE 或快捷方式。
2. 只想调整原图大小，取消「自动平衡」，填 50 到 100 的数值。比如 90 表示图案最长边占图标框的 90%。想换图就点「选择 PNG」，使用本地图片，宽高各不超过 2048 像素，文件不超过 4 MB。
3. 点「保存设置」，正常退出并重新打开 MacDock。想撤销，选中该应用点「恢复默认」，再重启 MacDock。

只影响程序坞。系统、启动台、任务切换器的图标保持原样。优先匹配固定项，其次匹配应用完整路径。商店应用或同名快捷方式请直接从列表选。工具在 `%APPDATA%\MacDock-Preview-V2\icon-adjustments` 内保存规则和图片副本，不修改软件文件。恢复默认会移除该条规则，旧图片副本仍保留在本机。

<details>
<summary>用脚本批量适配或自行编译图标工具</summary>

在解压目录或仓库根目录打开 Windows PowerShell 5.1。先列出目标，再把示例中的目标替换成列表里的完整一行。下列命令按需单独使用。

```powershell
.\scripts\Set-DockIcon.ps1 -List
# 给单个固定项调整大小，保留现有图案
.\scripts\Set-DockIcon.ps1 -Target 'shell:AppsFolder\Chrome' -Size 90
# 使用自己的 PNG，0 表示自动平衡
.\scripts\Set-DockIcon.ps1 -Target 'shell:AppsFolder\Chrome' -Image '.\my-icon.png' -Size 0
# 移除该条规则
.\scripts\Set-DockIcon.ps1 -Target 'shell:AppsFolder\Chrome' -Reset
```

[脚本源码](scripts/Set-DockIcon.ps1)和[图形界面](scripts/IconTool.cs)共用[图标规则](scripts/IconRules.cs)。如需重编，在仓库根目录运行 `powershell.exe -NoProfile -File .\scripts\Build-IconTool.ps1`，需要随 Windows 提供的 .NET Framework 4.x 编译器。若设备策略限制脚本，直接使用 ZIP 里的图形工具即可。

</details>

## 启动器和主窗口怎么归组？

**V49.2.4 更新**　程序坞会根据进程关系、安装目录和启动入口识别同一应用的窗口，减少启动器和主程序重复占用图标的情况。「最近使用」也会过滤文档、网页链接、脚本和常见安装程序。

右键应用图标，选「关闭当前窗口…」只请求关闭一个窗口。若要关闭整组，选「退出」并确认。应用仍可弹出保存或退出提示。若游戏未响应，请在游戏内退出。

## 如何连续操作多个后台应用？

**V49.2.2 更新**　打开顶部的「后台应用」面板，右键单击任一图标。选完菜单项后，面板会保持打开，可以接着右键其他图标。左键打开应用、点击面板外或按 Esc 可收起面板。

## 微信关闭窗口后怎么找回来？

**V49.2.1 更新**　顶部托盘里的微信图标现在悬停只高亮，单击唤回微信，右键打开菜单。这样可以避免未读消息预览抢走焦点，导致托盘提前关闭。其他应用的悬停方式保持不变。

普通点击微信图标或右键「打开」会先检查已有的微信窗口和托盘实例。识别到对应的后台实例时，优先尝试唤回，首次可能展开托盘。遇到多个实例或托盘没有自动响应时，请从托盘选择微信。彻底退出微信后再点图标会正常启动。Shift + 单击和中键保留新建窗口行为。

微信不同版本的窗口和托盘行为可能不同。有关识别和托盘回调的测试使用模拟窗口，尚未用真实登录账号逐版验证。

## 退出与恢复任务栏

- 先正常退出其他 MacDock 版本。它们共用单实例标识和用户登录启动项，不建议同时设置开机启动。
- 从左上角菜单选择「退出程序坞」。如果菜单栏已关闭，右键程序坞图标之间的空隙也可以退出。
- 如果程序意外中止后任务栏仍未恢复，先重新打开再正常退出。仍未恢复时，确认程序已经退出，在解压目录打开 PowerShell，运行 `.\macdock.exe --restore`。
- 想移除时，先取消开机启动，正常退出，再移除程序文件夹。个人设置和便签保留在用户目录。

## 本机数据与联网

- 设置和便签位于 `%APPDATA%\MacDock-Preview-V2`。便携版免安装，但会在本机写入数据。
- 窗口动画可能将最小化窗口的图像缓存在 `%LOCALAPPDATA%\MacDock-Preview-V2\snaps`。这些图片可能包含屏幕上的私人内容，请勿把缓存目录上传到公开 Issue。
- 新配置的「显示 AI 用量」默认关闭。已经用过预览版的用户会沿用配置里保存的开关，请先确认。开启后，程序会在本机读取 Claude Code、Codex、Antigravity 等工具的使用记录和部分会话信息。关闭后停止后续轮询。另行开启 Claude 限额查询后才会使用已有登录凭据向 Anthropic 请求额度数据。
- 天气功能会向 Open-Meteo 查询城市和天气。主动选择网页搜索会把搜索词交给浏览器打开。此版本没有接入上游的自动更新。

## 从源码构建

在 Windows 11 x64 安装 Rust 和 rustup。以下命令选择 Windows GNU 工具链，不改变其他项目的默认工具链。

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu test --locked --target x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu build --release --locked --target x86_64-pc-windows-gnu
Copy-Item -LiteralPath .\fonts -Destination .\target\x86_64-pc-windows-gnu\release -Recurse -Force
.\target\x86_64-pc-windows-gnu\release\macdock.exe
```

依赖已锁定在 `Cargo.lock`。请在 Windows 上构建以编译并嵌入 Genie 着色器。部分测试需要真实桌面、显示器或媒体应用，默认跳过。仓库包含运行用字体，常规构建不需要 Python。

## 来源与许可

代码沿用 [MIT 许可证](LICENSE)，保留上游版权声明。字体按各自许可证分发。[Inter](fonts/Inter-OFL.txt) 及由它生成的 Plate Display 和 Plate Text、[思源黑体](fonts/SourceHanSans-OFL.txt) 均附有 SIL Open Font License。Plate 字体的生成脚本在 [scripts/make_widget_faces.py](scripts/make_widget_faces.py)。

欢迎在 [Issues](https://github.com/Yuniuy/MacDock/issues) 反馈问题或提交建议。反馈 Bug 时，请提供 Windows 版本、显示器缩放比例及复现步骤，先去掉截图里可识别个人的信息。

## 赞赏支持

MacDock 免费开源。如果用着顺手，欢迎请作者喝杯咖啡，感谢支持！

| 微信支付 | 支付宝 |
| :---: | :---: |
| <img src="docs/sponsor-wechat.png" alt="微信赞赏码" width="220"> | <img src="docs/sponsor-alipay.jpg" alt="支付宝赞赏码" width="220"> |
