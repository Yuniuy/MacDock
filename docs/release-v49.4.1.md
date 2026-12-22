# MacDock V49.4.1 · Windows 11 x64

## Shut down and restart

- Addresses a report that clicking OK in the shutdown dialog did nothing. The old launcher ignored failures when starting a hidden shutdown command. The original Windows error was unavailable.
- Both actions now call ExitWindowsEx directly. MacDock temporarily enables the shutdown privilege already assigned to the user and restores its previous state afterwards. Failure to obtain the privilege or submit the request displays the system message and error code.
- The confirmation still defaults to Cancel. MacDock does not force-close apps or automatically retry. Save your work first. Even after Windows accepts the request, an application can delay or cancel shutdown.
- Tests cover cancellation, action selection, error propagation and privilege restoration. They do not power off or restart the test machine.

Quit the old dock, extract the complete ZIP and launch macdock.exe. Existing settings are reused. [Full V49.4 changes](https://github.com/Yuniuy/MacDock/releases/tag/v49.4)

## 关机与重新启动修复

- 针对点击关机确认后无反应的问题，移除了隐藏启动关机命令的路径。旧版没有检查启动结果，因此无法还原当时的具体系统错误。
- 关机、重启改用 Windows 原生接口 ExitWindowsEx。只在执行时临时启用当前用户已有的关机权限，随后恢复原状态。权限不足或提交失败时会显示系统消息和错误代码。
- 保留二次确认，默认选中「取消」。不会强制关闭应用或自动重试。请先保存文件，Windows 接受请求后，其他应用仍可能延迟或阻止关机。
- 已验证取消、操作选择、错误传递和权限恢复，测试未实际关机或重启。

正常退出旧版，完整解压 ZIP 后运行 macdock.exe，沿用原有配置。[查看 V49.4 完整更新](https://github.com/Yuniuy/MacDock/releases/tag/v49.4)
