# MacDock V49.7.1 · Windows 11 x64 · Portable / 便携版

[Download ZIP / 下载便携版](https://github.com/Yuniuy/MacDock/releases/download/v49.7.1/MacDock-V49.7.1-Windows-x64.zip) · [SHA-256](https://github.com/Yuniuy/MacDock/releases/download/v49.7.1/SHA256SUMS.txt) · [Changes / 代码变化](https://github.com/Yuniuy/MacDock/compare/v49.7...v49.7.1)

## English

### Restoring maximized windows

Thanks to @permanlin for [reporting the Chrome issue](https://github.com/Yuniuy/MacDock/issues/2). When restoring a group of windows, MacDock could ask Windows to restore the front window twice. This could leave a maximized window at its smaller size, even with animations disabled.

- MacDock now focuses a window already restored in the same batch without sending another restore request. Windows still controls the original size and position.
- We reproduced the duplicate request with a pair of Windows test windows. The fix passed mixed-window tests and eight Chrome restore cycles. The original Chrome symptom did not reproduce on our test PC before the fix, so feedback is welcome.
- If it happens again, please tell us how you minimized and restored Chrome and how many Chrome windows were open.

### Updating

From V49.7, open **Settings → General → Check for updates**. For a manual upgrade, quit MacDock, extract the entire ZIP to a new writable folder and run macdock.exe. Keep the fonts and scripts folders. Existing settings are reused. If you launch at sign-in, check the startup path.

This portable build is unsigned. Keep Windows security protections enabled. SHA-256 verifies the download but does not verify the publisher.

---

## 简体中文

### 修复窗口恢复时重复发送还原指令的问题

感谢 @permanlin 在 [Issue #2](https://github.com/Yuniuy/MacDock/issues/2) 反馈 Chrome 最大化后最小化，再从程序坞恢复时变成小窗口。批量恢复时，MacDock 可能对最前面的窗口发出两次还原指令。关闭动画后仍会经过这段逻辑。

- 本轮已经请求还原的窗口只获取焦点。原本是普通大小的窗口仍保留原有尺寸和位置。
- 我们用两个 Windows 测试窗口复现了重复还原。修复后，混合窗口测试和 8 轮 Chrome 恢复测试均通过。测试机上的 Chrome 在修复前也未出现相同症状，仍欢迎反馈。
- 如果仍有问题，请在 Issue #2 补充最小化和恢复的操作方式，以及当时打开的 Chrome 窗口数量。

### 升级方式

V49.7 用户可打开「设置 → 通用 → 立即检查更新」。手动升级时，先退出 MacDock，将 ZIP 完整解压到有写入权限的新文件夹，保留 fonts 和 scripts 目录，运行 macdock.exe。已有设置会沿用。启用登录启动的用户请核对启动路径。

此便携版未签名，请保留 Windows 安全防护。SHA-256 可校验下载内容，无法验证发布者身份。
