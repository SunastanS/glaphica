# Lua 迁移与 CPU 执行器删除记录

基线：`f70dae1`。Lua doc/stroke/dab 接口及三个 crate 的迁移已实现。
按用户后续要求，删除 CPU 执行器；测试体系由用户另行设计，本轮不新增测试体系。

## 删除范围

- CPU 图像图求值、stamp 绘制、笔触结果物化、双线性采样、窗口像素合成与上传呈现分支。
- `--backend` 选项、可选 GPU 初始化、CPU/GPU Frame 枚举。Engine 创建时初始化 Vulkan，渲染直接返回 GpuImage。
- `semantics.rs` CPU 执行场景、`gpu.rs` CPU/GPU 对照，以及 `gpu_resident.rs` 中依赖 CPU 结果的场景。
- 本轮新增的绑定、series 和直接目标契约测试；其余测试移除 CPU 分支和重复入口。

保留主机像素缓冲与文件格式转换，用于资源初始化、上传、显式读回和 EXR/PPM I/O。
现存几何、GPU 驻留/旧帧、拖色/遮罩、工作区、目录和热重载检查继续运行；不将其视作独立测试体系或完整验收。

## 当前运行记录

- 全工作区和测试目标编译通过。
- 剩余测试在 RTX 3090 上运行通过，启用 Vulkan validation 和 synchronization validation，未出现对应诊断。
- 窗口 smoke 完成首帧、绘画更新和 swapchain 重建，读回为 0。

窗口 smoke 通过应用内部调用驱动，不覆盖真实鼠标/键盘事件 E2E。渲染语义的独立验证留待后续测试系统。
当前日志和源码指纹见 [Vulkan 单执行器记录](../.dev-dashboard/evidence/vulkan-only-2026-11-15/verification.json)。
此前 [Lua 迁移记录](../.dev-dashboard/evidence/lua-migration-2026-11-15/verification.json) 对应删除前源码，仅保留历史观察；其中双后端一致性不作为正确性证据。
