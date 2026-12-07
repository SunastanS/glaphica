# Lua 构图与 dab 接口

实现入口：`glaphica-lua`。文档源码返回 doc render function；doc / stroke 函数均接收上下文并返回 Image，dab 函数返回操作列表。旧 `edit`、`on_stroke` 返回表、`ctx.temporary`、`ctx.stamp` 和 Lua `over` 已移除。

```lua
local canvas = resource("canvas")
local tip = round_tip(128, 0.8)
local normal_ctx = render_ctx { mode = normal, opacity = 1 }

local function on_dab(input)
    return { draw_stamp {
        pos = input.pos, image = tip, scale = input.state.radius,
        render_ctx = render_ctx { mode = add, opacity = input.amount },
    } }
end

local function render_stroke(ctx)
    local D = ctx:resource { size = ctx.target_size, initial = "clear" }
    ctx.set_target(D)
    ctx.set_tool(on_dab)
    ctx.state.radius = 10 * ctx.radius_scale
    ctx.spacing = 3
    return series_render {
        { ctx.original, normal_ctx },
        { pigment(D, ctx.color or {0.1, 0.2, 0.8, 1}, 0.7), normal_ctx },
    }
end

local function render_doc(ctx)
    ctx.set_target(canvas)
    ctx.set_tool(render_stroke)
    return series_render {
        { solid(384, 384, {1, 1, 1, 1}), normal_ctx },
        { canvas, normal_ctx },
    }
end
return render_doc
```

## 作用域

| 上下文 | target | tool | 其他字段 |
| --- | --- | --- | --- |
| DocContext | Resource 或 GUI_SELECT | stroke function 或 GUI_SELECT | `tools`：供宿主选择的名称 → stroke function 表 |
| StrokeContext | `input` 或本次创建的临时 Resource | dab function | `input`、`original`、`target_size`、`radius_scale`、`color`、`mapping`、`state`、`spacing`、可选 `interval` |
| DabInput | 从 stroke 绑定取得，操作无需指定 | — | `pos`、`pressure`、`speed`、`amount`、`start`、`state` |

`set_target(value)`、`set_tool(value)` 使用点号；`ctx:resource(spec)` 使用冒号。setter 更新上下文中的同名字段，同次构图中最后一次设置生效；构图返回后 setter 与资源创建函数失效。doc 可省略 target/tool，仅显示图像；stroke 必须提供二者。不绘制的 dab 可以返回空列表。

- `input` 是 Rust 已解析的文档目标 Resource；`original` 是笔前图像。读取 `input` 可反馈上一 dab 的完整编辑结果。
- `target_size` 是 `{width, height}`；临时资源也可使用其他合法尺寸。创建与赋予目标角色分别进行。
- `state` 默认是每笔新建的 Lua 表，通过 `input.state` 传递。平铺函数可在这里传递半径、图像、随机种子或上次位置；也支持普通 Lua 闭包。
- `spacing` 必须为有限正数，单位为目标资源像素；`interval` 若提供则为有限正秒数。`start` 表示当前路径段的首次 dab，路径离开编辑区域后会重新起段。
- `mapping(point)` 将显示图坐标映射到文档目标坐标，未命中返回 nil。相同目标出现多次时，`ctx.target_occurrence` 指定从底到顶遍历的第几个实例，默认 1；它取代依赖嵌套 over 结构的 child path。资源表选择不依赖画布点击。
- 直接 `ctx.set_target(ctx.input)` 时，执行器为该资源保留笔内可写版本；只有提交才发布。其他持久资源不可作为本笔写入目标。

## 资源与 GUI_SELECT

持久资源由 Rust 工作区管理，来自 `glaphica.yaml`。`resource("name")` 严格只接收一个名称；未知名称报错。`resources()` 返回按名称排序的 `{name, width, height, image}` 列表。二者仅在 doc 加载期间可用，doc 不再提供资源创建函数。stroke 仍使用 `ctx:resource {size=..., initial="clear"}` 创建临时资源。

配置中的 `solid` 初始化为真实可编辑资源，可传给 `set_target`，绘制后保存为 EXR。Lua `solid()` 构造图像节点，不能作为目标。持久资源显式读写、保存和命令详见 [工作区说明](../README.md#配置资源与热加载)。

```lua
local function render_doc(ctx)
    ctx.tools.paint = render_stroke
    ctx.set_tool(GUI_SELECT)
    ctx.set_target(GUI_SELECT)
    return canvas
end
```

宿主使用 `Document::tool_names()`、`select_tool(name)`、`select_target(id, occurrence, resources)` 解析绑定。未解析时文档仍可显示，`stroke_plan` 报告缺少选择；失败的选择不覆盖原绑定。显式绑定不接受宿主改选。候选工具表在 doc 返回时复制并校验。

这轮实现提供宿主接口，**资源表 GUI 尚未实现**；现有窗口使用显式绑定的示例。对 GUI_SELECT 文档，窗口保留显示并提示需要选择，不自行选中某个资源或工具。

## 图像合成

`Image = Resource | ImageGraph`。`series_render` 接收非空、连续的 `{Image, RenderContext}` 列表，按从底到顶合成；`series_render_up2down` 先反转完整列表项。两者都：

- 以透明图为底，输出宽高分别取所有输入的最大值；原点统一为 `(0,0)`。
- 对首项也应用它的 render context；范围外采样透明。
- 保留输入图的整体语义；对一个组施加 opacity 不会变成逐个子项施加 opacity。

`render_ctx {mode=normal, opacity=1}` 返回不可变配置。mode 默认 normal，另支持 add；opacity 默认 1，范围 `[0,1]`。对预乘颜色，先令 `S = source * opacity`：normal 为 `S + destination*(1-S.a)`，add 为 `S + destination`。图像合成与 stamp 共用模式和公式，分别执行。

保留 `solid`、`round_tip`、`pigment`、`opacity`、`mix`、`normalize`、`quad`、`mesh_map`、`mesh` 图像算子。round_tip 输出密度，示例使用 add 累积后通过 pigment 转换成覆盖率；不是把临时资源固定解释成颜料。

## draw_stamp

`draw_stamp {pos, image, scale=1, render_ctx, amount=1, transform, offset, sample_offset, mask, canvas_sampling=false}` 构造操作，只有返回到 dab 列表中的操作才执行。

- scale 必须为有限非负数。`scale=0` 是合法空绘制，不修改像素，也不中断笔触；Rust 在计算逆变换前处理零半径。
- 几何基准是 `[-1,1]²`，scale 是它在资源坐标中的缩放，即未变换时的半径；不随源图像像素分辨率变化。transform 默认为 `{1,0,0,1}`，是作用于缩放后几何的 2×2 矩阵。
- offset 平移落点；sample_offset 平移源采样坐标。两者默认 `{0,0}`。
- 默认把整张 image 映射到 stamp 四边形；canvas_sampling 使用落点处的画布坐标采样。mask 始终按 stamp 局部坐标采样，只取 Alpha。
- amount 是有限非负的源强度，独立于 `[0,1]` 的 opacity；例如密度累积可以超过 1。有效源为采样值 × amount × opacity × mask Alpha。
- 一个 dab 的所有源和 mask 使用写入前的资源状态求值，包括本次 dab 创建的新图节点。之后按返回顺序写入；后面的操作不会读到前面的写入，但会与更新后的目标像素混合。
- 列表必须连续且至多 128 项；完整列表解析与源图验证在写入前完成。错误取消活动笔触，保留已提交资源和历史。

临时 Resource 只在所属 stroke 中有效。后续 stroke 引用旧临时句柄会在构图或执行边界报错。GPU 上的在途图像与旧帧仍由执行器负责保留。

## 当前边界

这轮迁移 Lua API、操作提交和 crate 边界；GPU IR 仍是 [协议设计](gpu-ir.md)，现有渲染器仍直接编码 Vulkan。Resource rely graph 也尚未独立实现。非绘画工具的交互生命周期、资源表 GUI 和更多操作类型后续分别设计。

## 绘画输入

- `input.pressure`：归一化笔压 `[0,1]`；鼠标或设备未报告压感时为 `nil`。笔尖接触才绘画，悬停不绘画。鼠标与数位笔共用路径，不同时驱动同一笔。
- `input.speed`：当前输入段在**文档显示图坐标**中的移动距离 / 秒。窗口缩放先转换为文档坐标；速度不再随 Mesh 映射到目标资源而改变。它是基于应用收到事件的单调时钟估计，非硬件采样时间，也没有平滑。
- 起笔、路径断段后的第一个 dab，以及定时触发的 dab，`speed=0`。定时 dab 保留最近一次收到的压感。
- Mesh 切分保留原输入段比例，再按 dab 间距插值压感；两个端点都有压感时线性插值，否则该段的插值 dab 为 `nil`。同一输入段内移动 dab 使用该段速度。
- `amount` 保持原有绘制强度语义，Rust 不自动将压感或速度乘入强度、半径、间距。响应曲线由 Lua 决定。

例如在已有 `on_dab` 中使用压感控制大小，用速度让快划更细：

```lua
local function on_dab(input)
    local pressure = input.pressure or 1
    local radius = input.state.radius * (0.2 + 0.8 * pressure)
    radius = radius / (1 + input.speed / 800)
    return {draw_stamp {
        pos = input.pos,
        image = tip,
        scale = radius,
        amount = input.amount * pressure,
        render_ctx = render_ctx {mode = add, opacity = 1},
    }}
end
```

当前使用固定版本 `winit =0.31.0-beta.4` 的 Wayland tablet 输入。XP-Pen Artist Pro 24 Gen2 的实际驱动上报与笔感待实机确认。该版本 Wayland 后端在移动/按键事件中携带压感；完全静止而仅改变压力时，可能直到下一次移动才更新 Lua 输入。
