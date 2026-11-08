# 文件夹工作区存储验证 · 2026-11-07

用户认可文件夹工作区设计后实现。代码身份见 [source-manifest.json](source-manifest.json)，早期提案见 [workspace-storage-design.json](../workspace-storage-design.json)。

工作区包含原始 `glaphica.lua` 和 Lua 相对路径绑定的独立 EXR Resource；不烘焙显示图、MeshMap 或共享实例。EXR 使用 RGBA HALF 和 ZIP 无损压缩，保留原始通道值。GUI 不重写 Lua，热重载复用内存资源；Ctrl+S 保存改变的已提交版本，笔画中请求保存会延迟到笔画结束。删除脚本引用不丢弃尚未保存的资源。

## 已执行验证

以下是本轮工具执行结果的归纳；集成测试输出未另存为原始日志。测试由独立代理依据工作区契约设计，保留在 `glaphica/tests/workspace.rs` 和 `glaphica/src/live_reload_tests.rs`。

- CPU 工作区与 App 集成：`cargo test --offline --test workspace --bin glaphica` 通过。
- GPU 工作区与 App 集成：`VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 cargo test --release --offline --test workspace --bin glaphica -- --ignored --test-threads=1` 通过。
- 既有 CPU 语义、映射与笔刷契约：`cargo test --offline --test semantics --test mapping --test brush_contracts` 通过。
- 既有 GPU 对照、驻留与笔刷契约：`VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 cargo test --release --offline --test gpu --test gpu_resident --test brush_contracts -- --ignored --test-threads=1` 通过。
- `cargo check --offline --all-targets` 与 `cargo build --release --offline -p glaphica` 通过。

场景建立的保证：

- HALF 最小非零值、负值、HDR、半透明颜色及 alpha 为零时的 RGB 经保存重开原值恢复；两个显示实例只保存一份原 Resource。
- 修改 Lua 后继续画同一路径不会覆盖未保存笔迹；失败的候选声明不发布资源。移除 Lua 引用后仍能保存对应资源。
- 保存失败保留脏状态，修复文件路径后可以重试；成功保存后的版本身份与撤销重做一致，不额外持有旧 GPU 像素。
- GPU 编辑至首次保存读回为零；保存 4×2 原资源下载 128 B，后续干净保存和历史切换不增加下载。
- App 的保存请求在笔画提交后执行；取消的预览不落盘。Lua 源文件保持不变，新 App 能恢复笔迹。

## 独立进程与真实窗口

RTX 3090，Vulkan validation 与同步检查开启。三个实际进程均正常退出，未输出 validation/synchronization 诊断。完整命令、文件摘要及结果见 [cli-result.json](cli-result.json)。

| 流程 | 结果 | GPU 读回 |
| --- | --- | ---: |
| 新工作区，demo 绘画，显式保存并导出 | 创建 `glaphica.lua` 和一个 `images/ink.exr` | 5,406,720 B |
| 新进程打开同一工作区，再次保存并导出 | 导出字节完全相同；EXR 内容和修改时间、Lua 内容未变 | 4,096,000 B |
| 打开已保存工作区的窗口 smoke | 初始呈现、绘画、swapchain 重建通过；已保存文件未变 | 0 B |

日志：[保存](save.log)、[重新打开](reopen.log)、[窗口](window.log)。首次流程包含 256×320 原资源下载 1,310,720 B，加 640×400 显式显示导出 4,096,000 B。重开流程只有显式显示导出，干净保存没有下载。当前 GPU 缓冲每像素为 16 B，EXR HALF 原始通道每像素为 8 B。

## 范围

每个改变的 Resource 整张写入，单文件经临时文件完整替换；不提供整个工作区的跨文件事务。保存与压缩目前在主线程同步执行，大图保存耗时尚未测量。关闭不自动保存；跨会话撤销历史、运行中 Lua 闭包、资源图片的外部修改监控和 PNG 交换不在本轮实现中。当前记录验证数据路径与恢复语义，不代表性能基准或跨平台验收。
