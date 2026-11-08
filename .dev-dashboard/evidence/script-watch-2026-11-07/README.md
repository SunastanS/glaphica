# 脚本文件监控与外部编辑器闭环

观察归档：2026-11-07T01:27:43+08:00。源码：a328871 + worktree:cb22c17e1d57，逐文件哈希见 source-manifest.json。

## 实现与边界

GUI 默认打开工作目录的 glaphica.lua；首次缺失才从内置示例创建，已有文件原样读取。--script 指定已有文件。按路径每 250ms 读内容，连续两次一致才加载，不依赖 inode 或修改时间，因此支持编辑器 rename 保存。只在当前笔结束/取消且左键释放后应用最新候选。

新文档先加载并求值，成功才发布；同名同尺寸资源和历史保持。读取、加载、显示图计算失败时继续使用上一有效文档；错误保留于标题和终端，修复后自动恢复，R 强制重试。首次启动的已有脚本仍必须有效，初始失败需要修复再启动。Headless 保持单次执行，不创建默认工作文件。

这轮使用外部编辑器。现有窗口仅有绘画呈现和输入，没有文本编辑控件；内置编辑器的文本输入、选区、编辑历史和工具功能尚待设计，作为后续范围。

## 独立设计的行为验收

测试源为 glaphica/src/live_reload_tests.rs；由独立代理设计，覆盖完整编辑事务，而非重复文件监控实现。

- `cargo test --offline --bin glaphica live_reload_tests`：退出码 0。两组 CPU 场景验证真实文件 rename、稳定后加载、旧笔迹/历史、失败声明不泄漏、删除后恢复、相同文本不重复执行与 R 强制执行；以及笔画期间无效/多个有效版本合并，提交/取消后仅最新版本生效。
- `VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 cargo test --release --offline --bin glaphica live_reload_tests::gpu_saved_scripts_preserve_paint_and_history_without_readback -- --ignored --nocapture --test-threads=1`：退出码 0，RTX 3090，validation/sync 无错误。完整编辑、历史和新笔绘制至最终检查前 readback_bytes=0；最后显式读帧核对旧红笔画、新绿笔画和新蓝底色。

## 实际窗口

测试在临时工作目录启动 release 二进制，开启 Vulkan validation 与同步检查：

1. `glaphica --smoke-test --stats` 首次创建默认 glaphica.lua。完成初始呈现、绘画更新与 swapchain 重建，退出码 0，readback_bytes=0。日志见 smoke.log。
2. 在同目录再次启动 `glaphica --demo`，读取既有文件。外部以临时文件 rename 保存改变显示图的 Lua，观察 Lua updated；写入无效 Lua 后观察错误且进程存活；再次 rename 恢复有效脚本后观察 Lua updated。日志见 watch.log，汇总见 result.json。

第二个窗口验证后由测试主动终止进程，不将其当作正常退出验证。真实窗口试验确认事件循环会处理保存；画面像素、绘画与历史语义由上述完整 App 场景建立证据。没有本轮延迟 benchmark 或跨设备结论。
