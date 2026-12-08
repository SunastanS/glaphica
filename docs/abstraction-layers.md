# 抽象层与概念清单

状态：Lua 层已按 [Lua API](lua-api.md) 迁移；GPU IR 和独立 resource rely graph 仍为设计。实现基线为 `f70dae1`。
用户决定见 [设计原则](design-principles.md)，配套执行协议见 [GPU IR](gpu-ir.md)。
本文件是概念归属的依据；已包含 Rust 选择目标、独立 set_target，以及不同类型的 dab overwrite。

## 1. 分层与两种图

```text
Lua graph：doc/stroke render function 构图；dab function 返回绘制操作列表
    ↓ 构造 / 控制
Render graph：表达输入资源如何计算为输出资源，组织完整更新链
    ↓ 节点 render 生成资源操作
GPU IR：分配、初始化、区域复制、渲染等有序指令
    ↓ GPU context 编码、同步、提交
Vulkan queue

Resource rely graph：跨 render graph 的资源依赖关系
    为 render graph 的选择、失效传播、更新顺序提供依据
```

Resource rely graph 与 render graph 是不同粒度的图；它不是排在 GPU IR 下方的执行阶段。
前者回答“更新这个资源需要哪些资源”，后者回答“这些资源如何计算出这个结果”。

## 2. 每层拥有的概念

| 层 / 图 | 拥有的概念 | 输出 / 对下层的操作 |
| --- | --- | --- |
| Lua graph | 通用 render function、doc/stroke overwrite、临时资源、作用域内工具目标绑定；绘画工具的 dab/stamp 配置 | 通过 set_target 显式绑定最终资源或委托 GUI_SELECT；构造图，以 set_target 绑定临时操作目标 |
| Render graph | 图像节点、完整节点更新链、输入/输出资源、长期屏幕图、每笔临时编辑子图、绘画目标、逐 dab 更新、读写隔离策略 | 调度节点 render，将分配、初始化、复制和计算写成 GPU IR |
| Resource rely graph | 资源身份、资源之间的依赖、某个输出的生产 render graph、活动编辑依赖、失效传播 | 确定受影响的资源和依赖更新顺序 |
| GPU IR | GPU 资源引用、描述、区域、kernel、参数、读写访问、指令顺序 | 给 context 一份具体资源操作序列 |
| GPU context / Vulkan | 物理分配、布局、缓冲/纹理、barrier、命令缓冲、queue、完成跟踪 | 执行操作，报告提交与完成结果 |

**GPU IR 没有笔触、dab、绘画目标、读快照、当前绘画状态、预览、提交笔迹或撤销等概念。**
“每笔开始时分配”和“每个 dab 渲染”描述的是上层调用时机；相同 IR 指令也用于启动、重载、
后台更新或导出。IR 不根据这些时机改变语义。

## 工作区资源归属

Rust 工作区读取 `glaphica.yaml` 的脚本入口与持久资源表，负责创建、保存、删除登记和资源身份。Lua doc 通过 `resource(name)` 引用已有资源，不创建持久资源。配置 solid 初始化为可编辑资源；Lua solid 是 render graph 节点。stroke 上下文创建的临时资源仍随本笔生命周期释放。资源名、文件路径和 render graph 节点身份分别管理。工作区会话持有 glaphica.yaml.lock 文件锁并独占配置；笔触提交只更新运行时版本，read/write 显式完成磁盘同步。配置不热加载，Lua 图仍可重建；同步命令属于宿主资源管理，不进入 Lua 图或 GPU IR。

## 3. 图像、资源和存储的区别

- 资源：可被引用的图像身份，例如 A、B、W；具有尺寸和图像数据的含义。
- render graph 节点：描述一项计算，其输入资源经算法产生或更新输出资源；节点不是 GPU 分配。
- render graph 只处理完整图像及图像坐标中的区域，不区分连续存储还是 tile。
- GPU 资源引用：IR 操作的对象；同一对象可被多条指令更新。复制引用不会复制像素。
- 连续缓冲、纹理、tile、池分配属于 GPU 存储实现。改变存储布局不改变节点的图像语义；
  tile 边界采样、区域拆分和 halo 访问由下层保持与完整图像一致。
- 图像变化区域：上层用于失效传播和生成操作的依据；IR 的 region 是实际操作范围，
  不携带“为什么变脏”或“相对于哪个历史版本”的含义。

## 4. Resource rely graph 的准确含义

约定箭头 `X → Y` 表示“X 的生成依赖 Y”，因此计算次序沿箭头反向，失效传播也由 Y 指向 X。

常驻显示 render graph `G_screen(A,B,C) → W` 建立：

```text
W → A
  → B
  → C
```

doc 显式指定 B，或以 GUI_SELECT 让用户在 Rust GUI 中选择 B 为最终编辑目标，上层在笔触开始时构建临时编辑 render graph，内部有 D、E，形成：

```text
W → A
  → B → D
      → E
  → C
```

- `G_screen` 说明 A、B、C 经过哪些节点和算法得到 W。
- `G_edit` 说明 D、E 经过哪些节点和算法得到 B 的活动编辑结果。
- resource rely graph 把两个图的资源依赖连接起来。它不记录 stamp 参数、shader 或复制指令。
- D/E 更新时，需要沿反向依赖更新 B，再更新 W；A/C 可继续使用有效结果。
- 这张图是 DAG 示例，不是树约束；一个资源可以被多个 render graph 共享。
- 活动状态中每个输出使用一个明确的生产图/输入绑定。B 的临时生产关系替代其活动读取来源，
  不表示两个生产者可以无序竞争写 B。

笔触结束后由上层移除临时生产关系，B 使用已提交数据；取消时恢复先前绑定。D/E 在 GPU 上
是否仍有在途操作由 context 负责安全回收，但它们不再是活动 resource rely graph 的依赖。

### 4.1 原图和反馈如何避免依赖环

如果实际编辑图还读取笔前 B，则把保留的数据绑定为独立输入 `B_before`，依赖写为
`B → B_before,D,E`，而不是 `B → B`。B_before 属于上层的快照/历史概念；其实现可用复制或受保护存储。

如果本次 dab 读取上一 dab 的 B，上层在当前更新阶段把读取绑定到明确保存的输入，完成该阶段
后才推进活动结果。时间上的反馈不能表示成无阶段区分的即时自环。
同理，B 的编辑若读取依赖 B 的 W，需明确使用保留的 W 输入；直接加入 `B → W → B` 是即时循环，
构图边界报告依赖环。将来若需要迭代求解，要另行定义迭代阶段。

用户例子中的五条依赖保持原意；B_before 等是实际算法用到时才出现的附加资源。

## 5. 从一次绘画操作看调用链

这里描述上层生命周期，不新增 IR 生命周期指令。

1. Lua 提供 doc render function，其 tool 指定 stroke function 或 GUI_SELECT；doc.set_target 指定资源 B 或 GUI_SELECT；后者通过 Rust GUI
   的 resource 表解析最终编辑资源。GUI_SELECT 对应的具体工具解析关联待 GUI 设计明确。
2. Render graph 长期保存 `G_screen`；笔触开始时执行 stroke 图构造逻辑，脚本创建临时资源，
   使用 `ctx.set_target(D)` 绑定操作目标，以 stroke.tool 指向 on_dab，形成 `G_edit` 并接入资源依赖 D/E。
3. Render graph 决定哪些内容需要保留，调用 IR 分配、清零或区域复制；IR 只收到具体命令。
4. 每个 dab，Lua 的 dab overwrite 接收 input，返回带 render context 的绘制操作列表。
   上层将操作绑定到 set_target 指定的资源，按序组织局部绘制和后续图更新，再生成 IR。
5. context 按 IR 顺序执行。它不知道该序列属于一个 dab、多个 dab 或一次显示更新。
6. 上层在提交/取消笔触时切换资源绑定、处理历史并拆除临时依赖；IR 仅执行所需复制或渲染。

例如上层需要固定一份读取图像，生成 `CopyImage(B, R, region)`。R 是否被称为快照、
是否供多个 stamp 使用、何时不再需要，全部由上层决定。IR 的含义始终只是区域复制。

## 6. 概念归属索引

| 概念 | 归属 |
| --- | --- |
| 通用 render function、doc/stroke overwrite | Lua graph 与 render graph 的构图契约（精确 API 待定） |
| dab overwrite、draw_stamp 操作列表 | 绘画工具的输入/操作契约，类型与 doc/stroke render function 不同 |
| render context 的 mode、opacity 等 | 可供 draw_stamp 与图像合成操作复用的渲染配置，不负责目标选择 |
| 常驻屏幕图、临时编辑子图 | Render graph |
| 最终编辑资源 B | doc.set_target(Resource 或 GUI_SELECT)；GUI 模式由 Rust resource 表选择 |
| 临时操作目标 D | stroke 上下文的 set_target 绑定；不属于 resource 创建签名 |
| B_before、预览、历史、每 dab 读写隔离 | 上层资源/笔触管理与 render graph |
| 谁依赖谁、更新影响范围、生产图切换 | Resource rely graph |
| 节点算法、采样、量化、dirty 的映射 | Render graph / 节点 kernel |
| 分配、清零、上传、带 region 复制、带 region 渲染 | GPU IR |
| RAW/WAR/WAW 访问顺序 | IR 声明访问，context 实现同步 |
| queue 提交完成 | GPU context，与笔触提交不同 |
| 整张连续图或 tile | GPU 存储实现，不进入 render graph |

## 7. 组件边界

- `glaphica-gpu-ir`：资源描述和操作协议；无笔触与资源版本策略。
- `glaphica-gpu-vulkan`：GPU context 与 IR 执行。
- `glaphica-render`：render graph、节点行为和图级执行；资源依赖跟踪可先作为该 crate 的独立模块。
- 应用/Lua 侧：Lua graph 声明、FFI 参数、编辑会话及持久化。

概念边界先独立；resource rely graph 暂不为此单独创建包装 crate。

## 8. 工具与资源创建

通用 resource 不携带 paint_target。当前讨论采用：

```lua
local D = ctx:resource { size = ctx.target_size, initial = "clear" }
ctx.set_target(D)
```

D 是作用域内真实资源，可以参与任意编辑图；不固定为颜料量输入。
本文件的笔触与 dab 示例仅说明绘画工具；其他工具的输入方式及作用域另行设计。

## 9. 构图函数与 dab 函数

```text
doc/stroke overwrite：上下文 → RenderGraph
dab overwrite：DabInput → [DrawOperation]
```

前者构造长期显示图或临时编辑图，后者描述一次输入产生的绘制操作。
draw_stamp 使用 render context 的 mode、opacity 等配置，保留独立局部绘制实现；
over 保留图像合成实现。共享渲染配置不要求两种操作经同一节点执行。
GPU IR 最终收到 kernel、资源、region 与参数，不出现 Dab 指令。
详细示例及用户决定见 [设计原则第 9、10 项](design-principles.md)。

## 10. 作用域中的 tool / target

```text
doc
  target：Resource 或 GUI_SELECT，解析后得到最终编辑资源 B
  tool：stroke_function 或 GUI_SELECT
           ↓ 解析并调用 stroke_function
stroke
  target：本次操作资源 D（set_target 绑定）
  tool：on_dab
           ↓ 输入到来时调用
dab
  on_dab(input) → 绘制操作列表 → 对 D 操作 → 更新 B 与显示图
```

GUI_SELECT 是 doc.tool 的显式选择方式，由 Rust GUI 解析为 stroke function。
GUI 基于 resource 表，尚未设计完成；表项与函数的关联及选择变化生效时机待定义。
此处只确定上下层函数类型与目标角色，不规定 Lua 注册语法或所有工具都必须使用 dab。

## 11. 图像列表与顺序合成

脚本使用 series_render 或 series_render_up2down 表达图层列表，无需嵌套 over。
元素类型为 `(ImageGraph | Resource, RenderContext)`；配置逐项绑定图像。
series_render 按下到上排列；up2down 按上到下排列，等价于反转完整条目后调用前者。
嵌套图保持组边界；输出边界、初始底图和空列表契约尚待确定。

## 12. GUI

Lua 操作界面实例，egui 提供底层 GUI。现有 doc/stroke/dab 入口继续描述文档、工具和绘制操作。UI 如何调用编辑会话以及两类脚本如何组合，留待接口设计。

UI 脚本组织布局、读取控件返回值并编排编辑操作；宿主处理布局作用域和高密度控件内部的输入与绘制。面板私有状态随 Lua 实例，编辑器数据由 Rust 编辑会话拥有。

宿主只读视图提供同一过滤结果的行数和按位置读取的行数据。滚动容器根据视口与行高给出可见范围，Lua 据此组织每行控件。结果中的行号表示展示位置；编辑操作使用行所代表的对象身份。

资源面板示例：Interface 用资源名称和身份构造筛选结果，将可见行映射回资源。面板高亮仅影响显示；用户执行目标选择时，Interface 将资源 ID 和文档图中的 occurrence 交给已有的目标绑定操作。已解析的目标及其坐标映射属于编辑会话。改变滚动位置、筛选或高亮均不会改变笔触目标或推进 Core 的 revision。

## 原生角色工程

Rig 保存部件顺序、材质名称、UV/三角拓扑、睁闭两套 XYZ、旋转中心和创作姿态，不保存像素。从关键形插值、绕轴旋转得到二维位置，再为每个可见材质构造既有的 Mesh 节点，交给插件作为 `model_image()` 组合。渲染层不知道“眼睛”或“转头”。投影前后通过同一网格映射回原材质，所以修改预览中的眼线不是在画布截图上作画。

Studio 持有作者选择、对端点的编辑、临时播放姿态和建模历史；面板通过 Lua 视图发命令，不直接写项目文件。笔刷依然是 stroke/dab 图；非笔刷画布工具接收独立的指针事件，可以批量写关键形。应用在手势边界把模型与笔触历史按操作次序组织，工作区负责资源、模型和 PNG 交换。
