# Glaphica · Puppet Studio

一个窗口内画分层材质、编辑眨眼关键形、用带深度的网格制作三维转头。项目使用 Glaphica 原生格式，不需要 Live2D Cubism，也不生成 `.moc3`。

![在 Glaphica 实际窗口中绘制 Lumen 的分层眼睛材质](docs/verification/atelier/lumen-studio.png)

```sh
# 在仓库根目录运行（默认打开 Lumen）；要保留原作，请在副本上编辑
cp -r glaphica/examples/lumen /tmp/lumen-study
cargo run --release -p glaphica -- /tmp/lumen-study

# 从空白工程开始；目录必须为空或尚不存在
cargo run --release -p glaphica -- --new-puppet /tmp/my-puppet --size 384x384
```

- **Paint**：选材质图层，可直接画在变形后的角色上。内置 Ink、Soft、Eraser；Lumen 还带有独立的 `Moth dust` 插件笔刷。New 创建透明层，Import / Export 交换带 Alpha 的 PNG。
- **Mesh**：选 `Eye.L`，在 Open / Closed 两个关键形之间切换，拖动网点；选中网点可改 Z 深度。转头使用同一旋转中心，身体或背景可设为 Fixed layer。
- **Preview**：Blink 连续插值；Yaw / Pitch 或在画布上拖动会让头绕两个轴旋转。按空格演示或暂停。返回 Paint 修改眼线，已有模型无需重绑。
- **保存**：Ctrl+S 保存模型和有修改的原始材质，重开仍可编辑。S 导出当前姿态到工作区 `exports/pose.png`，不会把网线或界面写进图片。

[操作指南](docs/puppet-studio.md) · [程序导出的姿态对比](docs/verification/lumen-poses.png) · [工作区插件开发](docs/studio-plugins.md) · [Lumen 示例工程](glaphica/examples/lumen/README.md) · [实际窗口验收](docs/verification/atelier/README.md)

## 基础引擎与脚本绘画工作区

[开发仪表盘](.dev-dashboard/index.html)：固定能力模块、验收证据、缺口与下一步；可直接离线打开。

一个可运行的 Rust 桌面绘画原型：Lua 使用 doc / stroke render function 构图，并通过 dab function 返回每次落点的操作列表；原生运行时负责路径映射、dab 调度、预览与事务。绘画示例在左侧原图上绘画，右侧变形实例同步更新；空工作区只显示背景。

设计来源：[Glaphica 设计索引](https://chatgpt.com/space/page_6aed6e82fda4819196412418cd5de4d9)。窗口与 Vulkan 呈现沿用本地 `.delta` 工作树的显示原型。

## 运行

需要 Rust 2024 工具链、C 编译器（构建内置 Lua）以及 Vulkan 驱动；窗口模式还需要桌面会话。默认使用 Vulkan compute，启动日志和标题显示所选设备，优先选择独立显卡。GPU 后端要求 `shaderFloat64`，用于几何分类和 stamp 采样坐标。Lua 和预编译 SPIR-V 随程序提供，不需要安装 Lua 或 shader 编译器。

```sh
cargo run --release -p glaphica -- glaphica/examples
```

默认打开当前目录中的项目；在源码仓库根目录没有当前项目时自动打开 Lumen。也可以直接传入工作区目录：

```sh
cargo run --release -p glaphica -- ../glaphica_test
```

工作区入口由 `glaphica.yaml` 的 `script.main` 指定，相对路径以工作区根目录为准。空目录初始化为 `scripts/main.lua` 和 `resources: {}`，没有默认画布或笔刷。非空目录缺少配置时报错。`--workspace directory` 与直接传目录等价；旧 `--script` 入口已移除。

直接运行示例工作区，或复制它再修改 `script.main` 选择其他笔刷：

```sh
cargo run --release -p glaphica -- glaphica/examples
cp -r glaphica/examples /tmp/my-painting
cargo run --release -p glaphica -- /tmp/my-painting --headless /tmp/painting.ppm --demo --save
cargo run --release -p glaphica -- /tmp/my-painting --headless /tmp/reopened.ppm
```

无窗口模式执行一次配置和脚本，`--save` 保存改变的原资源，输出 PPM 为显示结果。`--demo` 通过笔触事务绘制三条曲线并检查撤销/重做，需要脚本绑定目标和工具。`--smoke-test` 在窗口中绘制、请求调整尺寸并呈现后退出，也需要绘画脚本。

## 操作

| 操作 | 功能 |
| --- | --- |
| 鼠标左键拖动 | 在 Lua 绑定的显示实例上绘画；绘画示例为左侧纸张 |
| 中键拖动 / 滚轮 / F | 平移 / 以光标为中心缩放 / 适配窗口 |
| 1–4 / [ 和 ] | 选择颜色 / 调整下一笔半径 |
| Ctrl+Z / Ctrl+Y 或 Ctrl+Shift+Z | 撤销 / 重做 |
| Esc | 取消当前笔触 |
| 在外部编辑器保存 Lua | 自动更新显示图、编辑映射与下一笔使用的回调 |
| R | 立即重读并重试当前 Lua 入口；正常保存无需按 R |
| L | 将当前工作区资源清单输出到启动终端，包含可直接复制的 Lua 引用 |
| Ctrl+S | 保存工作区中已修改的图像资源；绘画中按下会等待当前笔结束 |
| S | 将当前显示图像导出为启动目录下的 `glaphica-export.ppm` |

失去窗口焦点会取消当前笔触。离开可编辑区域会断开路径，但仍属于同一笔事务。绘画中收到的脚本更新会等当前笔结束或取消后应用；当前笔触期间不能手动重载或切换历史。导出为 sRGB PPM，透明区域合成到白底；它不是可继续编辑的项目文件。关闭应用不会自动保存图像，请先按 Ctrl+S；撤销历史只保留在当前会话。

## 配置、资源与热加载

```yaml
script:
  main: scripts/main.lua
resources:
  ink:
    file: images/ink.exr
  canvas:
    solid:
      size: [640, 400]
      color: [0, 0, 0, 0]
```

`file` 指向已有 EXR，文件缺失时报错。资源名与文件路径分开；路径必须位于工作区内部。同一文件不能绑定两个名称。`solid` 的颜色为线性 sRGB、非预乘 RGBA，分量范围 [0, 1]；初始化时转换为预乘 HALF 像素。

**配置中的 `solid` 是真实、可编辑的资源**。初始内容已由配置持久化；画上内容后按 Ctrl+S，程序生成 EXR 并将对应配置项改为 `file`。**Lua 的 `solid()` 是渲染节点**，不具有可编辑资源身份。

Lua 只引用名称，不负责创建持久资源：

```lua
local canvas = resource("canvas")
return function(ctx)
    ctx.set_target(canvas)
    ctx.set_tool(render_stroke)
    return canvas
end
```

`render_stroke` 由脚本自行定义。doc 可以省略 target/tool，仅用于显示。stroke 内仍可通过 `ctx:resource {size=ctx.target_size, initial="clear"}` 创建临时资源。

资源管理命令无需窗口或 Vulkan 设备：

```sh
glaphica /path/to/workspace list-resources
glaphica /path/to/workspace create-resource ink --width 256 --height 320
glaphica /path/to/workspace create-resource paper --width 640 --height 400 --color 0.96,0.94,0.88,1
glaphica /path/to/workspace delete-resource ink
```

`create-resource` 创建独立 EXR 并登记配置；默认透明，已有名称报错。`delete-resource` 解除登记并保留原图文件。这两个修改目录的 CLI 命令要求关闭编辑器。原生工作室可在运行中用 New/Import 增加材质或重新绑定已有材质，Remove 解除模型绑定；CLI 不允许删除仍被模型引用的材质。`list-resources` 查询磁盘资源表；窗口 L 键查询当前会话状态。

编辑器通过 **`glaphica.yaml.lock` 的操作系统文件锁**独占工作区，整个会话保持锁；第二个编辑器立即报错。退出或崩溃由系统释放锁，锁文件保留，不应手动删除正在使用的锁文件。普通文本编辑器不参与该锁协议；运行期间配置以会话内版本为准，保存会写回它，不合并外部 YAML 修改。

窗口热加载文档入口、配置的面板入口及登记模块的源码；每 250 ms 读取，两次一致后应用，活动手势期间延后。改 Lua 常量、`solid()` 尺寸和图结构会重新构图，已有资源内容和历史保留；失败继续使用旧图。配置资源表与 `script.main` 在启动时读取，运行中不因文件系统变化更新。

打开窗口后，在另一个终端显式同步单个资源：

```sh
glaphica /path/to/workspace write ink
glaphica /path/to/workspace read ink
```

- `write 名称`：当前提交版本 → 会话记录的磁盘来源。即使版本标记为已保存，也会重新写出；配置 solid 会生成 EXR 并改为 file。
- `read 名称`：会话记录的磁盘来源 → 当前资源。file 读取 EXR，尚未写成文件的 solid 恢复初始化内容。替换形成可撤销的历史项；撤销后可找回读取前未保存的笔迹。
- 读取要求尺寸匹配；文件缺失、损坏或新图渲染失败均不发布替换。命令只操作已有资源，不重新读取 YAML 或改变资源身份。
- 命令通过本地 Unix socket 交给已有编辑器进程执行；无会话时报错。笔触进行中返回忙碌错误，完成或取消后再运行。命令不结束笔触，不保存其他资源。

Ctrl+S 只下载并保存已修改的提交版本，绘画中请求会等待笔触结束。每笔提交仅更新内存/显存，不触发图像落盘。Lua 移除引用不会删除资源。EXR 使用原始预乘 **RGBA HALF + ZIP**，不烘焙背景或显示变形。单文件原子替换；多文件保存没有整体回滚。配置保存会重新序列化，YAML 注释不保留。

绘画和预览无 GPU 读回；显式 write 或保存改变的资源才下载像素，当前传输每像素 16 字节，EXR HALF 数据每像素 8 字节。I/O 同步执行，大图可能短暂阻塞交互。重新打开恢复配置、脚本和资源，不恢复历史。外部图像修改通过 read 显式采用；原生工作室另提供材质 PNG 导入、材质/姿态 PNG 导出；EXR 仍是可编辑项目的持久材质。

L 键、成功加载和保存会打印当前会话的资源名、尺寸、保存状态及可复制的 Lua 引用。Lua 在 doc 加载期间可调用 `resources()`，取得按名称排序的 `{name, width, height, image}` 列表。所有项均来自配置，不扫描目录；缓存的 `image` 可在 stroke/dab 回调里使用，查询函数只在 doc 加载期间有效。

旧工作区迁移：为已保存图像添加 `file` 项；尚无文件的画布显式添加相同尺寸的 `solid` 项，再把 `resource(path, width, height)` 改成 `resource(name)`。不会自动猜测旧脚本中的资源声明。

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

GPU IR、独立 resource rely graph、内置脚本编辑器与跨会话历史仍未完成；真实数位板的压感体验待设备验收。详细概念归属见 [抽象层清单](docs/abstraction-layers.md)。

历史验收材料保留在 `.dev-dashboard/evidence/`，其中截图和计时不代表当前接口版本。

### 修改 shader

```sh
glslc --target-env=vulkan1.0 glaphica-render/src/shaders/image.comp -o glaphica-render/src/shaders/image.comp.spv
glslc --target-env=vulkan1.0 glaphica/src/shaders/display.comp -o glaphica/src/shaders/display.comp.spv
```
