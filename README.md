# Glaphica 初版

[开发仪表盘](.dev-dashboard/index.html)：固定能力模块、验收证据、缺口与下一步；可直接离线打开。

一个可运行的 Rust 桌面绘画原型：Lua 使用 doc / stroke render function 构图，并通过 dab function 返回每次落点的操作列表；原生运行时负责路径映射、dab 调度、预览与事务。默认文档在左侧原图上绘画，右侧变形实例同步更新。

设计来源：[Glaphica 设计索引](https://chatgpt.com/space/page_6aed6e82fda4819196412418cd5de4d9)。窗口与 Vulkan 呈现沿用本地 `.delta` 工作树的显示原型。

## 运行

需要 Rust 2024 工具链、C 编译器（构建内置 Lua）以及 Vulkan 驱动；窗口模式还需要桌面会话。默认使用 Vulkan compute，启动日志和标题显示所选设备，优先选择独立显卡。GPU 后端要求 `shaderFloat64`，用于几何分类和 stamp 采样坐标。Lua 和预编译 SPIR-V 随程序提供，不需要安装 Lua 或 shader 编译器。

```sh
cargo run --release -p glaphica
```

默认打开当前目录，也可以直接传入工作区目录：

```sh
cargo run --release -p glaphica -- ../glaphica_test
```

目录入口固定为 `scripts/main.lua`。空目录（或尚不存在的目录）会从内置模板初始化；非空目录缺少入口时报错，不自动补建。资源路径相对工作区根目录，例如 `images/ink.exr`，而非 `scripts/`。`--workspace directory` 与直接传目录等价。

用外部编辑器修改 Lua 并保存，窗口会自动更新。也可复制示例作为自己的草稿，再指定文件：

```sh
cp glaphica/examples/airbrush.lua ./my-brush.lua
cargo run --release -p glaphica -- --script ./my-brush.lua
```

`--script` 指定的文件必须已经存在，其父目录就是工作区；不能与 `--workspace` 同用。首次加载的脚本必须有效；启动时出错需修复文件后重新启动。

无窗口模式不需要桌面会话，只执行一次脚本。使用 `--workspace` 或 `--script` 时会读取工作区中已保存的图像资源，额外传入 `--save` 才保存这次执行后的资源。两者都未指定时，同样打开当前目录并遵循上述初始化规则。窗口与无窗口模式都使用 Vulkan，运行环境必须提供 Vulkan 设备：

```sh
cargo run --release -p glaphica -- --headless /tmp/glaphica.ppm --demo
# 创建工作区、绘制演示并保存原始资源，同时导出显示图
cargo run --release -p glaphica -- --workspace /tmp/my-painting --headless /tmp/my-painting.ppm --demo --save
# 重新打开已保存的文档，只导出，不修改资源文件
cargo run --release -p glaphica -- --workspace /tmp/my-painting --headless /tmp/reopened.ppm
cargo test --offline
cargo test --release --offline --test gpu_resident -- --ignored --test-threads=1
# 安装了 Vulkan validation layer 时可同时检查同步
VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 \
  cargo test --release --offline --test gpu_resident -- --ignored --test-threads=1
```

`--demo` 通过实际笔触事务绘制三条彩色曲线，并检查撤销/重做。`--smoke-test` 打开窗口，绘制、请求调整尺寸、重建 swapchain 并完成呈现后自动退出；实际尺寸由窗口管理器决定。

## 操作

| 操作 | 功能 |
| --- | --- |
| 鼠标左键拖动 | 在 Lua 绑定的显示实例上绘画；默认是左侧纸张 |
| 中键拖动 / 滚轮 / F | 平移 / 以光标为中心缩放 / 适配窗口 |
| 1–4 / [ 和 ] | 选择颜色 / 调整下一笔半径 |
| Ctrl+Z / Ctrl+Y 或 Ctrl+Shift+Z | 撤销 / 重做 |
| Esc | 取消当前笔触 |
| 在外部编辑器保存 Lua | 自动更新显示图、编辑映射与下一笔使用的回调 |
| R | 立即重读并重试当前 Lua 文件；正常保存无需按 R |
| L | 将当前工作区资源清单输出到启动终端，包含可直接复制的 Lua 引用 |
| Ctrl+S | 保存工作区中新增或已修改的图像资源；绘画中按下会等待当前笔结束 |
| S | 将当前显示图像导出为启动目录下的 `glaphica-export.ppm` |

失去窗口焦点会取消当前笔触。离开可编辑区域会断开路径，但仍属于同一笔事务。绘画中收到的脚本更新会等当前笔结束或取消后应用；当前笔触期间不能手动重载或切换历史。导出为 sRGB PPM，透明区域合成到白底；它不是可继续编辑的项目文件。关闭应用不会自动保存图像，请先按 Ctrl+S；撤销历史只保留在当前会话。

## 编辑脚本与试画

1. 启动 GUI，用外部编辑器打开窗口标题或终端所示的 Lua 路径。默认文件是工作区的 `scripts/main.lua`；也可以使用上方复制出的 `my-brush.lua`。
2. 在 GUI 中画几笔，再到编辑器修改笔刷参数、Lua 回调或显示图并保存。
3. 窗口标题显示 `Lua updated` 后继续试画。新配置用于下一笔；已提交的同名、同尺寸 Resource 像素和撤销历史保留。

GUI 每 250 ms 读取文件内容，两次读取一致后应用；正常保存约 250–500 ms 生效，也支持编辑器以临时文件重命名替换原文件的保存方式。更新会整体重建显示图、编辑映射与下笔回调；修改已有 Resource 的尺寸会报错，不会清空它。

脚本读取、加载或新显示图计算失败时，窗口继续使用旧图与旧笔刷，标题持续显示错误状态，终端保留具体错误。修复后再次保存即可自动恢复，也可按 R 立即重试。编辑器保存 Lua 只更新代码；GUI 中的 Ctrl+S 保存图像，不改写源码。当前使用外部编辑器，内置文本编辑界面后置。

## 文档工作区与图像保存

一个文件夹就是一份文档。Lua 保存显示图、MeshMap、编辑目标和笔刷逻辑，每个持久 Resource 对应一个独立 EXR：

```text
我的作品/
├── glaphica.lua
└── images/
    ├── ink.exr
    └── mask.exr
```

```lua
local ink = resource("images/ink.exr", 256, 320)
```

资源名称是相对于工作区的 `.exr` 路径。首次声明时读取对应文件；文件不存在则按声明尺寸创建透明资源，首次保存时创建文件及父目录。路径不能离开工作区。现有示例已经使用这套命名；旧脚本中的 `resource("ink", ...)` 需改为 `resource("images/ink.exr", ...)`。

同一资源可以在多个显示实例中使用，磁盘只保存一份原图。纯色、固定 tip、图像图中间结果和笔触临时颜料不落盘。脚本重载时，同路径直接复用内存中的资源，不重新读文件；修改图结构不会覆盖尚未保存的笔迹。若 Lua 指定了尺寸，EXR 的尺寸必须与声明一致，不自动缩放。当前只读取单层、原点为零、无 deep 或额外分辨率、完整 RGBA HALF 通道的资源 EXR。

Ctrl+S 根据资源版本跳过已保存的图像，整张写入新增或改变的资源。保存范围包含当前会话加载过的全部资源：即使后来从 Lua 中移除引用，尚未保存的笔迹仍会保存；程序不自动删除磁盘文件。窗口标题中的 `unsaved images` 提示图像存在未保存版本。绘画中请求保存会排队，当前笔提交或取消后保存已提交结果。

EXR 使用 **RGBA HALF＋ZIP 无损压缩**，保留资源原始数值；颜色资源沿用线性 sRGB、预乘 Alpha，不叠加显示背景，也不进行色彩转换。保存是同步操作：每张图像先写同目录临时文件，flush、sync 成功后替换正式文件。单文件替换保持完整；多个资源逐个保存，不提供跨文件事务，后续文件失败不会回滚已经保存的文件。

保存 GPU 资源时会显式读回原图做编码，当前 GPU 缓冲每像素传输 16 字节；HALF 编码后每像素未压缩数据为 8 字节。普通绘画和预览仍在 GPU 上完成，未改变的资源再次保存时不会读回。当前保存和编码在主线程进行，大图保存可能暂时阻塞交互。

重新打开工作区恢复 Lua 和资源像素，不恢复撤销历史、临时颜料或 Lua 运行状态。图像文件的外部修改不自动重载，需重新打开文档才能读取；GUI 只监控 Lua。复制整个工作区即可带走脚本和已保存图像。PNG 作为导入导出格式保留在设计中，**本轮尚未实现 PNG 导入导出**；当前 S 和 `--headless` 导出的是显示结果 PPM。

## 发现与引用已有资源

从终端启动 GUI 后，首次加载、成功更新 Lua 和成功保存图像都会输出资源清单。在窗口内按 **L** 可随时重新列出，包括刚放入工作区的 EXR 文件和当前未保存的内存资源。清单的 `Lua reference` 列可以直接复制进脚本；引号、反斜线和控制字符已按 Lua 字符串转义。

清单的状态为 `unsaved`（当前提交版本未保存）、`saved`（与最后成功保存的版本一致）或 `on disk`（只发现文件，尚未加载）。已有内存资源会显示尺寸；磁盘项显示 `not loaded`，选择后才解码并上传。列表只描述已提交状态，绘画中按 L 不结束或提交当前笔触，也不把预览计入保存状态。它来自当前 GUI 进程，因而能看到尚未写入磁盘的内容。

在 Lua 的文档执行部分可以查询同一份清单：

```lua
for _, entry in ipairs(resources()) do
    print(entry.path, entry.width, entry.height, entry.loaded, entry.dirty)
end

local ink = resource("images/ink.exr") -- 已有资源，不需要重复尺寸
```

`resources()` 每次返回按相对路径排序的普通 Lua 表，包含所有会话已加载的持久资源及工作区递归发现的 `.exr` 文件，包括从最新脚本移除引用的资源。已加载项还提供 `entry.image`，可直接用于图像图；未加载项的 `width`、`height` 和 `image` 为 nil，`dirty` 为 false。清单不读取 EXR 内容、不创建 Resource、不上传或读回像素；后缀为 `.exr` 不代表格式已验证，真正选用时才检查。扫描跳过符号链接和不能表示为 UTF-8 的文件路径；显式引用后已加载的合法符号链接资源仍会列出。

`resource(path)` 优先取得已加载的 Resource；否则读取现有 EXR 并从文件头取得尺寸。文件不存在时报告错误，不创建透明图。需要新建时继续使用 `resource(path, width, height)`。已取得的引用跟随 Resource 的当前版本，包括后续绘画与撤销重做；它不是像素快照。

`resource()` 与 `resources()` 沿用文档加载作用域，不能在 `on_stroke` 或 `on_dab` 中重新查询目录或加载文件。可在文档执行时保存 `entry.image` 或 `resource(path)` 的返回值，由笔刷闭包后续使用。资源目录是本次查询得到的元数据表；排序、筛选与构图选择由 Lua 完成。终端清单不是交互式 Lua 控制台，脚本仍通过编辑保存来更新。

通过 `ctx.set_target(resource)` 绑定编辑目标；相同资源显示多次时，默认使用从底到顶遍历的第一个实例，也可设置 `ctx.target_occurrence`。

## Lua 接口

完整签名、作用域、GUI_SELECT、顺序合成与 dab 读写契约见 [Lua API](docs/lua-api.md)。源码返回 doc function；doc / stroke 通过 `set_target`、`set_tool` 连接，dab 返回 `draw_stamp` 列表。

旧返回表、`ctx.temporary`、`ctx.stamp` 和 Lua `over` 已删除；现有工作区脚本需要迁移。新示例不保留兼容分支。

## 代表性笔刷

| 示例 | 行为 |
| --- | --- |
| [painting.lua](glaphica/examples/painting.lua) | 圆笔，原图和变形实例同步显示 |
| [airbrush.lua](glaphica/examples/airbrush.lua) | 定时喷涂 |
| [scatter.lua](glaphica/examples/scatter.lua) | 每笔独立随机状态，多点散布 |
| [flat.lua](glaphica/examples/flat.lua) | 根据路径方向改变 stamp 矩阵 |
| [eraser.lua](glaphica/examples/eraser.lua) | 覆盖率遮罩擦除 |
| [smudge.lua](glaphica/examples/smudge.lua) | 预乘颜色与权重分别累积，读取前一 dab 的目标 |
| [feedback.lua](glaphica/examples/feedback.lua) | 同次 dab 先读取再写入，生成回声 |
| [logic.lua](glaphica/examples/logic.lua) | 分支、循环、每笔计数与动态落点 |

flat、scatter、eraser、smudge 共享 `images/brush-study.exr`，可先用 flat 铺色，再切换擦除或拖色。smudge 用一个临时图像的不同区域存放颜色与权重，区域间留出 stamp 半径的间隔；Rust 不识别拖色专用数据。

## 压感与速度

Lua dab 可读取 `input.pressure`（归一化笔压，未提供时为 nil）和 `input.speed`（文档图像单位/秒）。现有脚本不会自动改变笔感；响应曲线及示例见 [绘画输入](docs/lua-api.md#绘画输入)。窗口层升级并固定为 winit 0.31.0-beta.4，以接收 Wayland 数位笔事件。XP-Pen 实机上报尚待试画确认；静止时单独改变压力的更新受当前 beta 后端限制。

## 代码与验证

```text
glaphica（窗口、工作区、EXR）
    ├── glaphica-lua（Lua 构图、作用域、操作解析）
    │       └── glaphica-render
    └── glaphica-render（图像图、几何、资源、笔触事务、Vulkan）
```

渲染 crate 通过 `DabProgram` 获取操作，不依赖 Lua。静态 Rust 操作列表也实现同一接口。图像合成与局部 stamp 保持独立入口，共享混合模式与参数；每次 dab 返回的图像均在执行前校验并解析。

```sh
cargo test --workspace --offline
cargo test --workspace --release --offline -- --ignored --test-threads=1
```

CPU 执行器和对照测试已删除，本轮新增的 Lua 契约测试已撤回。测试体系由用户后续独立设计，当前运行记录见 [迁移验证](docs/lua-migration-verification.md)。真实窗口 smoke 只检查绘制、呈现和 resize；鼠标/键盘完整 E2E 仍需独立驱动真实事件，App 方法级测试不覆盖该边界。

GPU IR、resource rely graph、资源表 GUI、数位板压感事件、内置脚本编辑器、PNG 交换、跨会话历史均未完成。详细概念归属见 [抽象层清单](docs/abstraction-layers.md)。

历史验收材料保留在 `.dev-dashboard/evidence/`，其中截图和计时不代表当前接口版本。

### 修改 shader

```sh
glslc --target-env=vulkan1.0 glaphica-render/src/shaders/image.comp -o glaphica-render/src/shaders/image.comp.spv
glslc --target-env=vulkan1.0 glaphica/src/shaders/display.comp -o glaphica/src/shaders/display.comp.spv
```
