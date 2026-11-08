# Lua 资源发现与终端清单 · 2026-11-07

用户选择“先在终端显示资源清单，可复制路径到 Lua”。本轮已实现共享资源目录、`resource(path)` 获取和当前 GUI 进程的终端输出。源码身份见 [source-manifest.json](source-manifest.json)，此前提案保留在 [resource-interaction-design.json](../resource-interaction-design.json)。

## 实现范围

- `resources()` 在文档执行期间返回路径排序的条目：`path`、`loaded`、`dirty`，已加载项还有 `width`、`height`、`image`。
- 目录合并已加载持久 Resource 和递归发现的磁盘 `.exr` 文件；保留未保存、最新脚本不再引用的内存资源。磁盘项不解码，尺寸和图像引用暂为空；扫描跳过符号链接和非 UTF-8 路径。
- `resource(path)` 优先取内存，否则从已有 EXR 获取尺寸和原始像素；缺失时报错，带尺寸的原接口保留新建能力。加载仍参与完整候选的原子发布。
- GUI 初次加载、成功更新 Lua、成功保存后自动打印清单；L 手动刷新，输出已提交状态与可复制的 Lua 表达式。没有终端输入/REPL、资源面板或自动选择显示实例。
- 元数据表不持有像素版本，`entry.image` 引用资源身份；筛选和构图由 Lua 决定。Resource 与 `edit.path` 仍共同指定绘画实例。

## 独立测试与回归

本轮测试结果归纳如下；测试终端输出未另存原始日志。新增测试由独立代理根据交互契约设计，文件为 `glaphica/tests/resource_catalog.rs` 和 `glaphica/src/live_reload_tests.rs`。

- 新资源目录场景的 CPU 与 GPU 执行均通过。递归清单可包含损坏的、尚未选用的 EXR；查询不解码、不注册资源。Lua 当次声明后的清单立即反映新增资源，直接使用 `entry.image` 可以构图。
- 无尺寸获取成功读取原始大小和像素；已加载文件随后被删除时仍优先使用内存。未引用资源保留，已有引用跟随撤销与重做。失败候选的磁盘导入和新建声明均不发布，缺失路径不创建透明图或文件。
- 新 App 场景验证绘画中 L 不取消或提交笔画；输出表达式在 Lua 中能恢复包含中文、引号、反斜线、换行和其他控制字符的路径。
- GPU 新场景执行命令：`VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 cargo test --release --offline --test resource_catalog -- --ignored --test-threads=1`。目录查询前后 `upload_bytes` 不变；加载、绘画、查询及历史切换之后、最终显式检查像素之前 `readback_bytes=0`。
- 既有 CPU 语义、映射、工作区与 App 回归通过：`cargo test --offline --test workspace --test semantics --test mapping --bin glaphica`。
- 既有 GPU 工作区回归通过：`VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 cargo test --release --offline --test workspace -- --ignored --test-threads=1`。
- `cargo check --offline --all-targets`、release 构建与格式检查通过。

## 真实窗口

使用独立临时工作区，放入已有 `ink.exr`、含中文与引号路径的备用 EXR，以及一个尚未选用的损坏 EXR。实际 Lua 先调用 `resources()` 验证三个文件均未加载，再用 `resource("images/ink.exr")` 获取目标，验证清单只有该项获得尺寸和图像引用。

实际终端输出见 [window.log](window.log)，完整命令与观察见 [window-result.json](window-result.json)，执行的 Lua 见 [window-script.lua](window-script.lua)。终端正确列出一个 `saved` 和两个 `on disk` 项，备用路径的引号正确转义。真实窗口完成初始呈现、绘画和 swapchain 重建；保存文件保持不变，`readback_bytes=0`。RTX 3090，Vulkan validation 与同步检查开启，无诊断。

本轮验证资源发现、引用语义和数据传输边界，没有性能计时或跨平台验收。目录为每次查询时扫描；`dirty` 比较会话中的已保存版本，不监控外部资源文件修改。`resource()` 和 `resources()` 仍只在文档执行期间可调用，笔刷闭包可以继续使用此前取得的图像引用。
