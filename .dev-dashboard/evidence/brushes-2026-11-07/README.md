# 六种代表笔刷的实现验收

观察归档：2026-11-07T01:08:48+08:00。源码：a328871 + worktree:50de1813ebbe，逐文件身份见 source-manifest.json。

用户确认圆笔、喷枪、散点/多头、方向扁头、橡皮、拖色。它们共用 Rust stamp 与图像节点接口，策略由 Lua 定义；没有笔刷类型分派。新增的是通用仿射变换、局部 mask、mix、normalize 和路径片段 start 上下文。插件注册、加载与释放继续后置。

## 实际笔触

![实际 GPU 笔触](contact-sheet.png)

原始导出为同目录六份 PPM，PNG 仅转换格式，拼图仅缩放排列。它们是实际运行的图像输出，不是窗口截图或设计图。圆笔显示同一资源的两个实例；喷枪末端停留加深；散点由 Lua 多次调用产生；扁头由 Lua 计算方向。擦除与拖色先用同一脚本的 paint 模式铺三条颜色，再原源重载并横向操作；拖色表现为局部边缘搬移与柔化。

每例创建独立 GPU Engine，分包输入并实际 render、commit；擦除和拖色复用重载前的 Resource。amount 沿路径变化，喷枪末端 tick(0.6)。每例在最终 read_frame 前断言 readback_bytes=0；导出仅读取一帧：painting 为 4096000 字节，其余各 2359296 字节。stats.json 保存原始计数，不表示 GPU 执行用时或基准比较。

capture.rs 是生成代码，运行时临时放入 glaphica/examples/brush_preview.rs。命令为 `VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 cargo run --release --offline --example brush_preview`，退出码 0，随后移除临时 example。它输出到 /tmp/glaphica-brush-preview；不参与产品接口。

## 本轮行为检查

以下是执行结果的整理，不是逐行原始测试日志：

- `cargo test --offline`，退出码 0：CPU 图像语义、映射及新笔刷契约通过。
- `VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 cargo test --release --offline --test gpu --test gpu_resident -- --ignored --test-threads=1`，退出码 0：GPU 对照和驻留回归通过。
- 同环境 `cargo test --release --offline --test brush_contracts -- --ignored --test-threads=1`，退出码 0：独立设计的新增 GPU 场景通过。半透明与透明来源能跨 dab 传递，覆盖率为 1 或 0.5 时与预期 RGBA 一致；断段重置、提交、撤销重做正确。仿射橡皮仅修改手工枚举的 13 个像素，四通道同比例衰减；源和 mask 先读后写，只有 mask 引用目标时仍反馈当前草稿。所有驻留场景均在显式像素检查前断言零读回。
- 同环境 `cargo run --release --offline -p glaphica -- --smoke-test --stats`，退出码 0：初始呈现、绘画更新及 swapchain 重建完成；readback_bytes=0。Vulkan validation 和同步检查未报告错误。

新增永久测试由独立代理设计，位于 glaphica/tests/brush_contracts.rs；既有测试仅迁移 stamp 字段和接口。联合只读审查未发现源/mask 快照、反馈依赖、CPU/GPU 算式或仿射坐标契约不一致。

## 未验收部分

这些结果建立了通用接口可以表达六种行为的证据。笔感、默认参数与画师实际编辑复用体验待试画；拖色使用整笔加权平均，不模拟液体。尚未接入数位板，尚未进行当前版本性能计时或跨设备验证。完整产品验收范围仍未冻结。
