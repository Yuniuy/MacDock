# MacDock V49.7 · Windows 11 x64 · Portable / 便携版

[Download ZIP / 下载便携版](https://github.com/Yuniuy/MacDock/releases/download/v49.7/MacDock-V49.7-Windows-x64.zip) · [SHA-256](https://github.com/Yuniuy/MacDock/releases/download/v49.7/SHA256SUMS.txt) · [Changes / 代码变化](https://github.com/Yuniuy/MacDock/compare/v49.6...v49.7)

## English

### Upgrading from V49.6 or earlier

Quit Dock, extract the entire ZIP to a new writable folder and open macdock.exe. Keep the fonts and scripts folders. MacDock reuses your local settings. If you start at login, check the launch path. This first upgrade requires a manual download.

### Future updates

Go to **Settings → General → Check for updates**. Optional automatic checks are off by default. When enabled, MacDock checks GitHub for a stable release about a minute after startup and every six hours. Select **View update** to read the notes, then choose **Download**. After the SHA-256 check, select **Install and restart**.

Each new version gets one notification. You can cancel the download or check again later. The updater uses Windows PowerShell and contacts Yuniuy/MacDock on GitHub. It verifies the archive against the SHA-256 digest published by GitHub and attempts to restore previous files if replacement or startup fails. If your system blocks PowerShell, use the portable ZIP. Back up any custom edits to bundled files before updating.

---

## 简体中文

### 从 V49.6 或更早版本升级

首次升级需要手动下载。先正常退出程序坞，把 ZIP 完整解压到有写入权限的新文件夹，保留 fonts 和 scripts 目录，运行 macdock.exe。原有本机设置会沿用。已开启登录启动的用户请核对启动路径。

### 后续更新

打开「设置 → 通用 → 立即检查更新」。自动检查默认关闭。开启后，MacDock 在启动约一分钟后及此后每六小时向 GitHub 查询正式版本。点击「查看更新」阅读说明，选择「下载更新」，通过 SHA-256 校验后再点击「安装并重启」。

每个新版本只主动提醒一次。下载可以取消，稍后可手动检查。更新器使用 Windows PowerShell，访问 GitHub 的 Yuniuy/MacDock 仓库，按 GitHub 提供的 SHA-256 摘要校验压缩包。替换或启动失败时会尝试恢复旧文件。系统限制 PowerShell 时可手动下载便携包。若自行修改过随包文件，请先备份。
