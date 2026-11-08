# 初始状态核对记录

核对时间：2026-11-06T15:27:10+00:00
源码身份：a328871 + worktree:a8346dc84ba5；逐文件哈希见 source-manifest-initial.json。

本文件是对当前实现、测试定义及本会话此前工具输出的整理，不是新测试日志。测试的原始开始时间未单独归档，均发生在 2026-11-06 的前序实现工作中。仪表盘中的 evidence.observed_at 表示本次核对时间；不表示在该时刻重新运行了测试。源码身份在归档时采集，未追溯伪造旧运行的哈希。

## 此前执行与观察

- `cargo test --offline`：CPU 图像语义、路径分包、映射遮挡/镜像、历史和 Lua 重载用例通过。
- `VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 cargo test --release --offline --test gpu --test gpu_resident -- --ignored --test-threads=1`：RTX 3090 的图像对照与驻留用例通过，无 validation 错误。交互结束后先断言零读回，再显式下载与 CPU 参考结果比较。
- 最后一次 Lua 生命周期修复后，重跑同一配置的 `--test gpu_resident`，退出码 0；11 个用例全部通过。该次完成输出在本会话中已直接读取。
- `cargo run --release --offline -p glaphica -- --smoke-test --stats`（开启 validation 与同步检查）：初始呈现、绘画更新、swapchain 重建完成，`readback_bytes: 0`。
- `logic.lua --headless --demo --stats`：双侧落点与交替半径可见；读回 2359296 字节，对应最终 384×384×16 导出。该导出不当作交互读回。

## 对行为的判断

Lua 的分支/循环/闭包、动态颜料量和位置、同 dab 读写隔离、逐次 f16 舍入、过期句柄/脚本错误整笔取消、点映射后保持目标 Image 中笔尖尺寸，具有此前通过记录和当前对应测试。源文件与测试名由每个仪表盘条目引用。

当前项目内没有独立保存的原始 benchmark、profile 或窗口截图。旧 README 耗时来自已替换的圆形/source-over 接口，不能表示本版加速。没有本版延迟、GPU pass 时间、GPU 内存峰值、真实热点或跨设备性能结论。

## 当前源码检查得到的缺口

- Lua 入口仍是单份文档；无独立插件发现、加载与生命周期系统。
- 工具与窗口操作逻辑仍主要在 main.rs；尚未提供 Lua 工具和 UI 扩展。
- 没有项目持久化、图像导入；导出仅为合成到白底的 sRGB PPM。
- 鼠标/demo amount 为 1；尚未接入数位板事件。
- 部分局部更新仍整图 GPU copy；无三角形空间索引。这些是候选优化点，不是已测出的瓶颈。

## 用户确认

首页关心已完成能力、缺口和下一步，性能为第二视图。固定模块为脚本与插件、笔刷与颜料、图像与变形、绘画交互、项目与历史、GPU 与内核。目标用户是懂一些脚本语言的画师；笔刷、图像图、交互工具和界面都应可由 Lua 插件扩展。模块已确认；具体完整工作流、平台/设备和产品验收分母尚未冻结，因此 baseline.confirmed=false。
