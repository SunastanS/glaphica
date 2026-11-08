# Glaphica 初版

[开发仪表盘](.dev-dashboard/index.html)：固定能力模块、验收证据、缺口与下一步；可直接离线打开。

一个可运行的 Rust 桌面绘画原型：Lua 声明图像、编辑实例和 stamp 句柄，并通过 `on_dab` 决定每次落点的写入；原生运行时负责路径映射、dab 调度、预览与事务。默认文档在左侧原图上绘画，右侧变形实例同步更新。

设计来源：[Glaphica 设计索引](https://chatgpt.com/space/page_6aed6e82fda4819196412418cd5de4d9)。窗口与 Vulkan 呈现沿用本地 `.delta` 工作树的显示原型。

## 运行

需要 Rust 2024 工具链、C 编译器（构建内置 Lua）以及 Vulkan 驱动；窗口模式还需要桌面会话。默认使用 Vulkan compute，启动日志和标题显示所选设备，优先选择独立显卡。GPU 后端要求 `shaderFloat64`，用于几何分类和 stamp 采样坐标。Lua 和预编译 SPIR-V 随程序提供，不需要安装 Lua 或 shader 编译器。

```sh
cargo run --release -p glaphica
```

GUI 默认把当前目录作为文档工作区，加载并监控其中的 `glaphica.lua`；文件不存在时，从内置 `painting.lua` 模板创建。也可以指定工作区目录，目录不存在时一并创建：

```sh
cargo run --release -p glaphica -- --workspace ~/Pictures/我的作品
```

用外部编辑器修改 Lua 并保存，窗口会自动更新。也可复制示例作为自己的草稿，再指定文件：

```sh
cp glaphica/examples/airbrush.lua ./my-brush.lua
cargo run --release -p glaphica -- --script ./my-brush.lua
```

`--script` 指定的文件必须已经存在，其父目录就是工作区；不能与 `--workspace` 同用。首次加载的脚本必须有效；启动时出错需修复文件后重新启动。

无窗口模式不需要桌面会话，只执行一次脚本。使用 `--workspace` 或 `--script` 时会读取工作区中已保存的图像资源，额外传入 `--save` 才保存这次执行后的资源。两者都未指定时，使用内置模板进行一次临时运行，不创建默认工作文件。默认仍使用 GPU；`--backend cpu` 显式使用 CPU 参考实现，在无 Vulkan 的环境也能导出：

```sh
cargo run --release -p glaphica -- --headless /tmp/glaphica.ppm --demo
cargo run --release -p glaphica -- --backend cpu --headless /tmp/glaphica-cpu.ppm --demo
# 创建工作区、绘制演示并保存原始资源，同时导出显示图
cargo run --release -p glaphica -- --workspace /tmp/my-painting --headless /tmp/my-painting.ppm --demo --save
# 重新打开已保存的文档，只导出，不修改资源文件
cargo run --release -p glaphica -- --workspace /tmp/my-painting --headless /tmp/reopened.ppm
cargo test --offline
cargo test --release --offline --test gpu --test gpu_resident -- --ignored --test-threads=1
# 安装了 Vulkan validation layer 时可同时检查同步
VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 \
  cargo test --release --offline --test gpu --test gpu_resident -- --ignored --test-threads=1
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

1. 启动 GUI，用外部编辑器打开窗口标题或终端所示的 Lua 路径。默认文件是启动目录下的 `glaphica.lua`；也可以使用上方复制出的 `my-brush.lua`。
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

取得 Resource 不等于选定显示实例：同一资源可以通过多个 MeshMap 显示，绘画仍需用 `edit.resource` 和 `edit.path` 明确所用实例。

## Lua 接口

基础例子见 [`painting.lua`](glaphica/examples/painting.lua)、[`airbrush.lua`](glaphica/examples/airbrush.lua)、[`feedback.lua`](glaphica/examples/feedback.lua) 和 [`logic.lua`](glaphica/examples/logic.lua)，代表性笔刷清单见下方。文档返回：

```lua
local tip = round_tip(128, 1)
local canvas = resource("images/canvas.exr", 384, 384)
return {
    image = canvas,
    edit = {resource = canvas, path = {}},
    on_stroke = function(ctx)
        local paint = ctx.temporary()
        local draw = ctx.stamp{target = paint, image = tip, radius = 10}
        return {
            draft = over(ctx.original,
                pigment(paint, ctx.color or {0.1, 0.2, 0.8, 1}, 0.7)),
            program = {
                spacing = 3,
                on_dab = function(input)
                    draw{amount = input.amount}
                end,
            },
        }
    end,
}
```

图像构造函数：

- `resource(path)`：取得已有 Resource，优先使用内存，未加载时从 EXR 推导尺寸；缺失时报错。
- `resource(path, width, height)`：以工作区内相对 `.exr` 路径声明资源；不存在时按尺寸创建透明图，已有资源需尺寸一致。
- `resources()`：列出资源元数据与已加载的图像引用，字段见上文。三个接口均在文档执行期间调用。
- `solid(width, height, {r,g,b,a})`：颜色使用 **线性 sRGB、非预乘** 数值，范围 0–1；默认 alpha 为 1。
- `round_tip(size, hardness)`：生成 `size × size` 的固定圆形颜料量纹理；`hardness` 在 0–1 之间。它是普通图像源，stamp 不内置圆形绘制逻辑。
- `pigment(input, color, opacity)`：将输入 alpha 通道中的颜料量 T 转为带颜色的预乘 RGBA。覆盖率为 `min(1.05 * (1 - exp(-T)), 1) * opacity`，再乘颜色；颜色约定同 `solid`，opacity 在 0–1 之间。
- `over(bottom, top)`：Normal/source-over 合成，输出边界沿用 bottom。
- `mix(bottom, top, mask)`：按 mask 的 alpha 在两张预乘图像之间插值，输出为 `bottom × (1 - m) + top × m`，其中 `m = clamp(mask.a, 0, 1)`；输出边界沿用 bottom。透明 top 可用于局部擦除。
- `normalize(input, weight)`：将 input 的 RGBA 除以 weight 的 alpha；权重为零处输出透明，输出边界沿用 input。可将累积的加权颜色和累积量还原成平均颜色。
- `opacity(image, amount)`：作用于完整组图像。
- `quad(width, height, {{x,y}, ...})`：按左上、右上、右下、左下给出四个输出顶点。
- `mesh_map{source={{x,y}, ...}, positions={{x,y}, ...}, triangles={{1,2,3}, ...}}`：不可变网格映射，顶点索引从 1 开始，后面的三角形覆盖前面的三角形。
- `mesh(image, mapping, width, height)`：将图像映射到显式输出边界，允许组合后映射和多次嵌套映射。

`edit.path` 从显示根节点走到指定 Resource：over/mix 的 1 是 bottom、2 是 top，mix 的 3 是 mask；normalize 的 1 是 input、2 是 weight；opacity/pigment/mesh 的 1 是 input。绑定区分同一资源的不同显示路径。初版由 Lua 显式选择实例，尚无点击选择工具。

`on_stroke(ctx)` 每笔只运行一次。`ctx.original` 是不可变原始像素快照，`ctx.target` 是可观察当前预览的目标引用。`ctx.temporary()` 声明临时资源；旧笔触的临时引用不能在新笔触中使用。`ctx.radius_scale` 和可选的 `ctx.color` 传入界面选择。

`ctx.mapping({document_x, document_y})` 查询所选实例的预计算逆映射，返回目标资源坐标 `{x,y}`，不可编辑处返回 nil。这里输入的是文档坐标，窗口缩放和平移由界面先移除；`on_dab` 的 input.position 已经是目标资源坐标，不应再次传给 mapping。该查询只映射单点；笔尖半径、position 和 offset 均使用资源像素，画出的笔迹再通过文档 MeshMap 显示。

在 `on_stroke` 中调用 `ctx.stamp{...}`，声明固定源图像与目标，取得可调用的 Lua 函数句柄：

- `target`、`image`、`radius`：必填，target 必须是本笔临时 Resource，radius 必须有限且为正。
- `offset={x,y}`：相对写入位置的偏移，默认零。
- `transform={xx,xy,yx,yy}`：二维线性变换，默认单位矩阵；`radius × transform` 将局部 `[-1,1]²` 映射到落点附近的目标资源坐标。Lua 可据此控制笔尖旋转、长宽比和剪切；矩阵必须有限且可逆。
- `canvas_sampling=false`（默认）：把整个源图像映射到笔尖局部正方形，按局部坐标双线性采样。设为 true 时改用目标资源的像素坐标采样源图像；此时 transform 仍决定写入区域。
- `sample_offset={x,y}`：在上述采样坐标上增加偏移，单位为源图像像素，默认零。
- `mask`：可选固定图像，始终按笔尖局部坐标采样，以其 alpha 乘源图像的 RGBA。它独立于 canvas_sampling 和 sample_offset，可给画布取色提供柔软的笔尖轮廓。

声明中没有 amount。句柄只可在所属笔触的 `on_dab` 回调中调用，不能留到下一笔使用；图像、mask、目标和 canvas_sampling 在声明后固定。

`program` 指定原生调度参数和必需的 Lua 回调：

- `spacing`：资源像素中的 dab 间距，必须为正；首次有效输入立即落一个 dab，新路径片段重新计间距，末端不额外补 dab。
- `interval`：可选的固定时间间隔（秒）；沿用最近有效输入的位置和 amount 追加 dab。离开有效区域暂停落点，不补画离开期间的 dab。
- `on_dab(input)`：接收 `{position={x,y}, amount=..., start=...}`，start 只在首个有效 dab 或路径断段后的首个 dab 为 true。通过调用已声明的句柄记录本次写入，例如 `draw{amount=input.amount}`。回调不需要返回值，可以不调用任何句柄，也可以按需要调用多次。

每次调用句柄都必须给出有限、非负的 amount，允许超过 1。它就是最终累加量，运行时不会再隐式乘一次 input.amount。可选 `position` 默认为 input.position，还可覆盖 `radius`、`transform`、`offset` 和 `sample_offset`。stamp 将采样值乘 mask alpha（若有）和 amount 后逐通道累加到目标，不执行 source-over；颜色和显示不透明度由图像图决定。

回调可使用 Lua 分支、循环和闭包状态。在 `on_stroke` 内创建的局部变量供本笔各次回调共享，下一笔重新创建；笔触计划不支持克隆。调用句柄时只记录写入请求。回调结束后，运行时先求值所有被调用句柄的源图像和 mask，再按调用顺序写入。因此同一 dab 的后一个 stamp 看不到前一个 stamp 刚写入的内容。`ctx.original` 始终读取笔触开始时的快照，临时 Resource 或 `ctx.target` 可读取此前 dab 的结果。固定 tip 在缓存有效期间只生成一次；缓存淘汰后可重新生成。

原生输入接口为 `Engine::feed_path(&[BrushInput { position, amount }])`。路径按资源距离生成 dab，并在相邻输入之间线性插值 amount；定时 dab 使用最近的 amount。当前鼠标输入和 `--demo` 都提供 amount 1，数位板事件接入尚未实现。映射断段会重置路径间距，但不会重新调用 on_stroke。

回调报错、动态参数不合法或执行失败会取消整个活动笔触，丢弃临时像素，不发布目标版本或新增历史。取消不回滚 Lua 全局变量等脚本副作用；需要每笔独立的状态应声明在 on_stroke 内。

默认 `painting.lua` 使用 `round_tip(128, 1)`，回调以 input.amount 调用句柄，整笔颜料经 `pigment(..., color, 0.7)` 显示。`airbrush.lua` 使用软 tip、input.amount × 0.08 和定时落点。`feedback.lua` 顺序调用两个句柄，量分别为 input.amount × 0.15 和 × 0.3；第二次以画布坐标读取上一 dab 的临时颜料 T，整笔使用 opacity 0.8。`logic.lua` 展示量阈值、平方响应、循环生成双侧落点和笔内计数状态，动态改变资源坐标中的 position 与 radius，可通过 `--script glaphica/examples/logic.lua` 加载。

## 代表性笔刷

六种笔刷共用 stamp 累加和图像节点接口。笔刷行为、量响应、opacity 和笔内状态由 Lua 声明；Rust 提供局部变换、采样、累加和图像运算，不按笔刷名称分派。示例中的普通函数接收配置表，直接修改参数或复制函数即可复用；当前没有插件包装与动态模块加载。

| 示例 | 检验的表达能力 | Lua 中的关键策略 |
| --- | --- | --- |
| [`painting.lua`](glaphica/examples/painting.lua) | 圆笔与多显示实例 | 固定硬 tip、颜料累积、整笔 opacity |
| [`airbrush.lua`](glaphica/examples/airbrush.lua) | 喷枪 | 软 tip、小量累积与定时落点 |
| [`scatter.lua`](glaphica/examples/scatter.lua) | 散点/多头 | 确定性随机序列、循环调用同一句柄、局部偏移 |
| [`flat.lua`](glaphica/examples/flat.lua) | 随方向旋转的扁头 | 从相邻 dab 求方向、旋转与长宽比矩阵；断段重置方向 |
| [`eraser.lua`](glaphica/examples/eraser.lua) | 局部擦除 | 累积覆盖量，经 opacity 渲染后将原图插值到透明 |
| [`smudge.lua`](glaphica/examples/smudge.lua) | 拖色/涂抹 | 从前一落点读取上一 dab 的预览、累积加权颜色与量、归一化并混合 |

可独立运行，例如 `cargo run --release -p glaphica -- --script glaphica/examples/scatter.lua`。试改参数时建议先复制到自己的工作区目录中，再用 `--script` 指定它；资源 EXR 相对于该脚本所在目录保存。保存 Lua 后自动更新，同路径、同尺寸的 Resource 保留内容，新的配置用于下一笔。散点每笔使用相同初始随机种子，便于比较脚本变化；可在 Lua 中自行改变种子策略。

擦除和拖色需要先有可修改的颜色。复制对应示例作为草稿，在文件顶部把 `config.mode` 改为 `"paint"`，运行后用 1–4 切色铺几笔；再将 mode 改回 `"erase"` 或 `"smudge"` 并保存，窗口自动更新后在已有笔迹上操作。背景纸色仅属于显示图；擦除会露出纸色，拖色从持久绘画 Resource 取色，不把纸色混入透明区域。默认擦除/拖色模式在空白画布上没有可见效果，直接执行 `--demo` 也不会自动生成测试底图。

拖色的两次写入共用同一 dab 的读取快照：颜色累积资源记录 `Σ(采样颜色 × tip × amount)`，权重资源记录 `Σ(tip × amount)`；normalize 求平均颜色，pigment 将权重转为覆盖率，再由 mix 合成。第一 dab 只记录位置，断段后的第一 dab 也不拖色。该示例检验反馈和局部混合，采用整笔加权平均策略；它不模拟液体或真实颜料输运。擦除和拖色的 opacity 均作用于图像图，amount 改变覆盖量的累积速度，两者独立。

## 已实现的语义和范围

Resource 使用 RGBA16F 数值格式。持久绘画目标表示线性、预乘 Alpha 的颜色；临时颜料资源保存累积量，数值可以超过 1，应先经 `pigment` 转成颜色再合成。GPU 版本持有不可变连续缓冲，CPU 参考版本使用 64×64 稀疏 COW tile；工作图像使用连续 f32 缓冲或 Raster。像素中心为 `(x+0.5,y+0.5)`，边界外透明，CPU 双线性采样跨 tile 取样。共享表达式可复用相同输入版本下的结果，组和每一层 MeshMap 的中间采样边界保持不变。

编辑使用重心逆向映射和嵌套路径；最上层无效三角形不向下穿透，手性不包含窗口视图。路径会检查经过的所有三角形边界，经过空洞、折叠或不连续覆盖切换时断段。提交前原资源不变；预览替换所有文档引用；提交发布具有完整目标边界的版本并建立一个历史版本对，零 dab 也可提交有效 draft。取消或执行错误不发布临时像素。

写入图先产生目标 Resource 的新版本，显示图再通过 Resource 读取该版本。`Engine.render` 将暂存版本放入显示快照，文档中该资源的所有实例一起更新。opacity 是颜料到颜色的渲染策略，改变它不改变 stamp 的 amount 或已经累积的 T。

临时 T 经 Pigment 和 draft 合成后，提交目标 Resource 的 RGBA 版本。提交或取消都会丢弃临时 T 与本笔显示参数，历史只保留撤销重做所需的资源版本。笔触结束会解除回调引用并触发 Lua 垃圾回收，避免不可达的 Lua 图像对象拖住 GPU 版本；脚本显式保存的全局引用仍按 Lua 可达性保留。

纯色、固定 tip 生成、颜料显示、source-over 合成、遮罩插值、加权归一化、组不透明度、网格采样及 stamp 累加的逐像素运算由 Vulkan compute 执行。CPU 负责 Lua 声明与回调、路径映射、dab 调度、脏区元数据、事务与历史。GPU 不可用或执行出错时会明确报错，不会静默回退到 CPU。

GPU 图像由可持有的版本句柄表示，`evaluate_image` 记录计算，`submit` 提交而不读回，`read_image` 才显式取得 CPU 像素。输入批次内的多个 dab 按顺序编码，最多每 64 个 dispatch 提交一批；三个提交槽分别保留自己的命令、描述符和缓冲引用，完成 fence 后才允许复用。内存池总预算 512 MiB，压力下先回收可重算缓存和已完成的工作，不回收仍被历史、快照或预览帧持有的像素。当前 GPU 资源以 f32 保存已舍入的 f16 数值，每像素占 16 字节；历史会消耗预算，预算不足时报错并保持已发布版本，不自动淘汰历史或读回到 CPU。

GPU 提交只发布已提交计算的完整 draft 句柄；撤销、重做、Lua `ctx.original` 和 `preview()` 都保留版本引用，不下载像素。后续笔画直接读取原有 GPU 版本。空白画布和临时资源在 GPU 清零；非空 CPU 参考版本仅作为导入源上传。原目标的恒等 Resource/Snapshot 草稿复用版本，不增加历史；其他草稿按版本身份提交，不再通过 CPU 逐像素比较去重，因此像素相同的不同计算结果也可能增加撤销步骤。每个 ResourceVersion 的 CPU/GPU 存储互斥，CPU 求值器明确拒绝 GPU 版本，避免读取过期的 CPU 副本。

存储按对象职责区分，没有将旧版的 atlas/tile 模型覆盖到全部资源：

| 对象 | 当前表示与边界 |
| --- | --- |
| 持久 Resource / Undo | GPU 后端强持有不可变 GPU 版本；CPU 参考后端保留稀疏 64×64 RGBA16F COW 版本 |
| 笔触临时资源 | GPU 连续缓冲，逐 stamp 在 GPU 上执行 f16 舍入；绘画中不转回 CPU tile |
| Solid / RoundTip / Pigment / Over / Mix / Normalize / Opacity / Mesh 中间图像 | 按声明尺寸的连续 f32 工作图像，允许不同尺寸与非 tile 整数倍边界 |
| MeshMap | 不可变几何和独立顶点缓冲；每一层映射分别采样，不与相邻映射合并 |

源版本、MeshMap 顶点和节点结果有有界缓存，节点缓存同时核对表达式身份和输入 GPU 缓冲身份。缓存命中不重新上传或执行图像算子。

写入边界产生相对已知版本基线的 dirty 矩形，多个 dab 的变更取并集。目标 Resource 版本将变化范围交给显示图；Over、Mix、Normalize、Pigment、Opacity 局部传播，MeshMap 考虑双线性采样范围并按三角形保守映射到输出空间。基线用弱引用记录，不强持有版本历史链。基线身份不匹配或缓存缺失时全量重算，不尝试恢复任意旧版本的脏区。

局部更新仍分配新结果，先整图 GPU copy 旧结果，再仅对 dirty 区域 dispatch，以保护历史和旧 Frame 的不可变性。因此当前优化减少了逐像素计算，整图复制带宽仍然存在；尚未实现三角形空间索引。读取 `ctx.target` 的反馈笔刷可能在两个显示帧之间生成多个 draft，最终差分基线与显示缓存不匹配时也会退回全量计算。

窗口与计算共享 Vulkan device/queue。窗口缩放、双线性采样、棋盘底色和 sRGB 转换都由 GPU 完成，然后直接复制到 swapchain。输入事件只标记显示需要刷新，在实际 redraw 时统一求值；不丢弃路径样本和 dab。静态平移/缩放不重新求值文档图像，也不读回或重新上传文档像素。

CPU 参考后端通过 `--backend cpu` 运行同一脚本、路径和事务。GPU 后端的普通绘画、预览、提交、撤销重做、脚本重载和窗口呈现均不读回。工作区保存、PPM 导出及返回 CPU Raster 的显式检查接口（`read_frame`、`read_resource`、`read_image`、`evaluate`）会下载像素；`Gpu::stamp` 返回驻留版本。尚未实现 GPU 历史压缩/分页、后台 CPU 工作线程、通用 Render IR、负资源原点、自定义 shader、通用笔刷状态字节码、数位板压感事件接入、动画、多窗口、跨会话历史恢复或 PNG 等通用图像导入导出。

优化参考了本地 `~/Code/legacy-glaphica` 的 GPU 常驻、FrameBatch、完成后回收与直接呈现思想，默认笔刷沿用其颜料量与渲染 opacity 分离的思路。新版由 Lua 声明两个图，固定圆形纹理通过通用 stamp 反复采样；资源和 MeshMap 的脏区传播不依赖旧版固定 atlas 或相同 tile index。

使用 `--stats` 查看计算运行时的提交、等待、上传/读回字节、dispatch 像素和缓冲复用计数。dispatch/传输计数包含已经记录但随后取消的批次，呈现 pass 不计入计算运行时的 dispatch 数。计数用于确认数据路径，不能替代 GPU 执行计时。

初版会限制图像尺寸、Lua 内存/指令数、图求值工作量和单次输入的 dab 数，超限返回错误。Lua 只开放基础语言与 table/string/math/utf8，不开放文件、进程或动态模块接口。

## 代码与验证

| 文件 | 职责 |
| --- | --- |
| `storage.rs` / `graph.rs` | 像素版本、COW tile、图像求值 |
| `geometry.rs` | 三角命中、预计算单点映射、嵌套路径断段 |
| `gpu.rs` / `gpu_graph.rs` / `shaders/image.comp` | Vulkan 计算设备、缓冲/同步、图调度与逐像素算子 |
| `script.rs` | Lua API、stamp 句柄与 dab 回调、实例绑定、原子文档重载 |
| `workspace.rs` / `image_file.rs` | 工作区资源路径与保存版本、EXR 加载和单文件完整替换 |
| `stroke.rs` | 输入量插值、dab 调度与快照、事务和历史 |
| `main.rs` / `display.rs` / `renderer.rs` | 交互、显示颜色转换、Vulkan 呈现 |

检查由输入所属的组件负责：文档加载验证显示图，`Engine::begin` 一次验证笔触图、静态 stamp 参数和全部源图像的合计预算。句柄调用的动态参数在输入边界检查。进入 `ActiveStroke` 后，图结构、资源 ID 和尺寸固定，CPU/GPU 图像执行不再重复预检；`Engine::render` / `render_snapshot` 接受调用者已经验证、资源布局保持不变的图。独立的 `graph::evaluate` / `Gpu::evaluate_image` 仍负责原始输入的预检。

每个 dab 完成回调记录后，把所需源表达式解析成明确的图像，再传给 stamp 执行器；GPU 调度传入完整的输出尺寸和 dispatch 区域，底层不再猜测区域或重验缓冲区别名、容量、usage。`MeshMap` 只能经构造器建立有效拓扑，`GpuImage` 只暴露只读访问。真实设备导入、分配、提交和窗口错误仍在各自边界处理。

独立设计的回归测试覆盖跨 tile 采样、组不透明度、嵌套映射的中间采样、dab 读写隔离、完整 draft 提交与撤销、脚本重载原子性、临时资源作用域、路径分包/计时，以及折叠和遮挡处的输入断段。

GPU 对照和驻留测试独立运行（默认测试不要求显卡），覆盖工作组尾部、透明初始化、资源版本、组边界、嵌套映射/镜像/退化面、stamp 像素、dab 反馈和事务。测试在交互结束时检查零读回，再显式下载结果与 CPU 比较；还覆盖多个 dab 合批、ROI 工作量、缓存失效、跨提交槽的旧帧保留、执行失败后的事务恢复、多笔 Lua 反馈、重载、历史分支截断，以及缓存淘汰后的旧历史/preview 快照。软件 Vulkan 也能用于正确性检查，不能据此推断硬件性能。

2026-11-07 代表性笔刷阶段的验证：CPU 语义与预计算映射测试通过；RTX 3090 release 的 GPU 对照、驻留及新笔刷契约测试在 Vulkan validation 与同步检查开启时通过。独立设计的新增用例检查半透明与透明颜色跨 dab 传递、分数覆盖率、路径断段重置和撤销重做；仿射遮罩擦除只修改预先枚举的像素并同比例衰减 RGBA；源图与 mask 在任何写入前求值，只有 mask 引用目标时也能读取当前草稿。这些 GPU 场景在显式检查像素前确认读回量为零。

默认 GUI `--smoke-test` 完成初始呈现、绘画更新及 swapchain 重建，`readback_bytes` 为 0。六个实际 Lua 示例的 GPU 笔触及记录见 [预览](.dev-dashboard/evidence/brushes-2026-11-07/contact-sheet.png) 与 [验收说明](.dev-dashboard/evidence/brushes-2026-11-07/README.md)。擦除和拖色先通过同脚本的 paint 模式铺色，再重载原模式；六例均在最终导出前保持零读回。笔触图检查表达能力，笔感仍需画师试画。

上述笔刷阶段未做性能计时或复验软件 Vulkan；计数器只用于检查数据路径。

2026-11-07 脚本监控阶段的独立集成验证覆盖：原子替换保存、错误与删除后的修复、同名资源及历史保留、笔画中多个版本合并与提交/取消后生效、R 重试相同内容。CPU 与 RTX 3090 GPU 场景通过，GPU 编辑事务在最终显式检查前保持零读回。真实 GUI 另验证了默认文件首次创建、复用既有文件、外部保存更新、错误保留旧文档及修复恢复；窗口 smoke 的绘制、呈现和 resize 仍通过。记录见 [脚本监控验收](.dev-dashboard/evidence/script-watch-2026-11-07/README.md)。

2026-11-07 工作区存储阶段的独立 CPU/GPU 集成验证通过：EXR 保留 HALF 原值和透明 RGB，共享实例只保存原资源；热重载、失败候选和移除引用不丢失未保存笔迹；保存失败可重试，Ctrl+S 等待笔画结束且不保存取消的预览。另用两个独立进程保存、退出并重开，显示导出字节完全一致，干净保存不重写文件；已保存工作区的真实窗口 smoke 仍为零读回。Vulkan validation 与同步检查开启，未出现诊断。保存下载原资源、导出下载显示结果，交互不下载。具体命令、边界与日志见 [工作区存储验收](.dev-dashboard/evidence/workspace-storage-2026-11-07/README.md)。

2026-11-07 资源交互阶段验证通过：目录发现不解码未选用文件，`resource(path)` 无尺寸加载，`entry.image` 跟随绘画与历史，失败候选不发布资源。终端表达式可正确复制包含中文、引号与控制字符的路径；绘画中按 L 不改变事务。CPU 回归与 RTX 3090 GPU 场景通过，目录查询不增加上传或读回；实际窗口的资源清单、Lua 查询、绘画和 resize 通过，读回为零。记录见 [资源交互验收](.dev-dashboard/evidence/resource-catalog-2026-11-07/README.md)。

### 历史测量：旧笔刷版本

以下结果来自 **2026-11-06 的旧圆形/source-over stamp 实现**，早于本轮固定 tip、amount/Pigment 和显示脏区传播改动，不能代表当前脚本的性能或验证结果。RTX 3090，release，未启用 validation；同一 `--headless … --demo` 流程执行三次取中位数，包含初始化、三笔绘画、撤销重做及 PPM 导出，不是帧率或单个 shader 耗时。

| 工作负载 | 同步接入版 GPU | 驻留/合批 GPU | GPU 历史版 |
| --- | ---: | ---: | ---: |
| `painting.lua` 默认演示 | 1.5608 s | 0.2138 s | 0.1775 s |
| `feedback.lua` 反馈演示 | 19.6760 s | 0.2509 s | 0.1875 s |

旧版本另验证过窗口流程零读回、CPU/GPU 导出一致、RTX 3090 与 llvmpipe 数值/驻留回归，以及预算拒绝后历史保持有效。这些历史记录不替代当前接口的验证。

### 修改 shader

修改 shader 后用 `glslc` 重建随仓库提供的 SPIR-V，再运行 GPU 对照测试：

```sh
glslc --target-env=vulkan1.0 glaphica/src/shaders/image.comp -o glaphica/src/shaders/image.comp.spv
glslc --target-env=vulkan1.0 glaphica/src/shaders/display.comp -o glaphica/src/shaders/display.comp.spv
```
