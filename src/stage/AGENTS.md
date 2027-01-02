# 台前调度

遵循[根目录约定](../../AGENTS.md)。本区负责侧栏、台前分组、窗口停放与切换。系统任务栏、应用图标缓存、Dock 配置、普通最小化动画和快捷切换器 UI 分别由其所属区域维护。

## 修改边界

| 区域 | 文件与状态所有者 | 调用约束 |
| --- | --- | --- |
| 生命周期和对外接口 | `mod.rs` 的 UI 线程本地 `RAILS`，每块屏幕一个 `Rail` | 统一管理启停、屏幕变更、全屏阻断和常驻设置。先核对 `runtime` 事件和配置入口 |
| 输入与跨线程选择 | `input.rs` 的窗口过程、`TRACK_TAP`、`PICKS` 和 `cancel_tap` | 经现有事件队列交给 UI 线程。跨线程传递最新选择，处理前复核 PID、焦点请求及窗口有效性 |
| 窗口和分组 | `window.rs` 的 `Id`、`Entry` 和停放标记，`groups.rs` 负责扫描与核对 | 使用 `shell` 的窗口信息、Dock 已有的过滤规则。用户主动最小化的窗口不能当作调度停放窗口恢复 |
| 切换与过渡 | `switching.rs` 管理意图、异步恢复和跟随，`flight.rs` 拥有过渡轨迹与交接画面，`motion.rs` 计算姿态 | 仅对仍有效的同一窗口操作。系统异步恢复请求发出、首帧交接和窗口真实可见是三个独立状态 |
| 分屏豁免 | `snap.rs` 的系统贴靠判定（`IsWindowArranged`）与半屏/四分磁贴几何兜底 | 供 `mod.rs` 的左缘手势和 `switching.rs` 的停放路径识别 Windows 分屏窗口。动态加载 `user32!IsWindowArranged`，拖动分屏分隔线改变比例后仍能识别；旧系统回退到 DWM 可见边框与监视器工作区比对（带容差）。调整判定或容差需同步其单元测试 |
| 侧栏与布局 | `sidebar.rs` 决定开合和逐帧推进，`layout.rs` 管理行次序、滚动、命中与缩放 | 复用主循环节拍。收起或静止后不引入轮询。重排时按窗口身份转移悬停和速度 |
| 绘制和预览 | `paint.rs` 提交各层，`card.rs` 绘制底图，`preview.rs` 持有 DWM 缩略图与合成资源 | 复用 `gfx::Surface` 和已有绘图工具。关闭、切换模式及提交失败都要释放资源。预览失败只影响对应卡片，保留正常设备上的透视效果 |
| 中断保护 | `guard.rs` 的首次预览标记和启动恢复 | 依赖 `config` 的局部持久化接口。写入失败保留线索，避免覆盖其他用户设置。图标模式不创建实时预览 |

跨区通过 `crate::stage` 已有接口协作。涉及公共事件、配置或调用签名时，先同步消费者及兼容方案。优先在内部模块实现私有方法，跨文件只放宽到 `pub(super)`。多分支开发先合入 `mod.rs` 的共享接口和状态约定，再按窗口与分组、切换与布局、渲染与输入的依赖顺序集成。各分支不要同时改动 `Rail` 字段、消息枚举或同一测试夹具。

## 验证

- 每个单元运行 `cargo check --locked --all-targets`、`cargo test --locked stage:: -- --test-threads=1` 和 `rustfmt --edition 2021 --check src/stage/mod.rs`。缓存齐全时可加 `--offline` 到 Cargo 命令。
- `tests.rs`、`preview_tests.rs`、`probes.rs` 和 `overdrive.rs` 与 `overdrive/` 分担通用、预览、原生与性能回归。保留 `stage::tests::`、`stage::probes::`、`stage::overdrive::` 等完整测试名，移动后用 `cargo test --locked -- stage:: --list` 比较清单。
- 布局、绘制、底图、回放或插桩发生变化时运行 `python -B tools/overdrive/test_profiles.py -v`，再按[快照说明](../../tools/overdrive/README.md)从提交生成独立测试工程。对相同分辨率、时钟和输入做比较。
- 原生交互只在指定隔离环境逐项执行。核对最大化恢复、异步切换中关闭窗口、拖动中取消、显示器热插拔、常驻和图标模式互切、前台遮挡、资源回收与异常中断后的设置。保持测试窗口和配置独立，不记录用户窗口内容。编译和枚举测试名不能证明实机表现。
