# MacDock · Windows 11 桌面程序坞

把鼠标沿着程序坞扫过去，图标会依次抬起。下雪时，再扫一次就能把玻璃边缘的积雪推开。

**[下载 Windows 11 x64 便携版 · V49.2](https://github.com/Yuniuy/MacDock/releases/download/v49.2/MacDock-V49.2-Windows-x64.zip)**　·　[版本说明与校验值](https://github.com/Yuniuy/MacDock/releases/tag/v49.2)　·　[中文使用说明](docs/quick-start.zh-CN.txt)

下载上面的 ZIP，右键选择「全部解压」，保留 `fonts` 文件夹，双击 **`macdock.exe`**。GitHub 绿色 Code 按钮下载的是源代码。

> 首次启动默认隐藏 Windows 任务栏。想恢复时，点左上角菜单里的「退出程序坞」。AI 用量统计默认关闭。程序会在本机缓存部分窗口画面，详见下方的[数据说明](#本机数据与联网)。

<p align="center"><img src="docs/cover.png" alt="MacDock · Windows 桌面，从未如此优雅" width="600"></p>

**Yuniuy 的独立维护版**，基于 [Jayson Christopher Lim 的 MacDock 0.8.4](https://github.com/GodrezJr2/MacDock/tree/22c6498d3637e7d3de081573e7df2db1c25d77f4)。V49.2 是本分支的发布编号，Rust 包版本沿用上游的 0.8.4。面向 Windows 11 x64，使用 Rust、Win32 和 Direct3D 11。

## 可以先试试

| 想看什么 | 怎么操作 |
| --- | --- |
| 积雪与常雨 | 左上角菜单 → 雨雪特效 → 常雪或常雨。选「随天气」时，降水取决于天气数据。 |
| 窗口回弹 | 点击正在使用的应用图标，窗口吸入时再点一次，就能中途反向展开。 |
| 桌面概览 | 按 `Ctrl + Alt + F3`，从窗口预览中选回应用。右侧的显示桌面按钮可以把窗口暂时移开。 |
| 搜索和换算 | 按 `Alt + Space`，试试输入 `12英寸转厘米`。快捷键被其他软件占用时，点顶部放大镜。 |
| 小组件 | 左上角菜单 → 编辑小组件。右键卡片调整内容，天气组件可设置城市。 |
| 音乐 | 用支持 Windows 系统媒体控制的播放器播放音乐，移到左侧媒体区切歌或暂停。网易云红心依赖全局快捷键，见[使用说明](docs/quick-start.zh-CN.txt)。 |

这个分支调整了图标视觉大小、玻璃效果、窗口动画和小组件，保留雨雪、音乐与多屏支持。外观设置做了精简，图标尺寸、放大倍率和底部间距采用统一预设。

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

反馈问题时，请提供 Windows 版本、显示器缩放比例及复现步骤，先去掉截图里可识别个人的信息。
