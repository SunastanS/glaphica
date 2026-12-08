# 用户设计决定与设计倾向

整理日期：2026-11-15。来源：本项目对话中的用户修正。
这是后续组件设计的约束记录。Lua 实现契约见 [Lua API](lua-api.md)；下面保留用户决定及决定当时的未定细节。具体分层协议见
[抽象层清单](abstraction-layers.md)与 [GPU IR](gpu-ir.md)。

## 已明确的决定

### 1. 概念放在拥有它的层，调用时机不下沉成底层语义

用户明确：IR 没有“每笔开始”“每个 dab”的概念，这些是上层调用它的时机。
IR 也不拥有读快照、当前绘画状态等概念；它提供带 region 的复制和渲染操作。
Lua / render graph 可以有笔触、dab 和相关状态。下层只接收已经解析的资源操作。

后续实现：需要快照时，上层安排资源与复制；需要历史或取消时，上层管理保留内容和绑定。
不要在 GPU IR 中添加 Stroke、Dab、Snapshot 等业务指令，也不要用隐式不可变版本代替显式复制。

### 2. 区分 render graph 与 resource rely graph

Render graph 描述一些资源如何渲染出另一份资源，拥有完整节点更新链。
它处理完整图像，不区分连续存储或 tile。屏幕图长期存在，每笔可以建立临时编辑子图。

Resource rely graph 描述跨 render graph 的资源依赖。例如屏幕图以 A/B/C 生成 W，
编辑 B 的临时图使用 D/E，则依赖为：

```text
W → A
  → B → D
      → E
  → C
```

后续实现：把算法节点与资源依赖分别建模；资源依赖用于失效传播和调度，节点图负责具体计算。

### 3. 通用 render function，提供 doc / stroke 两级 overwrite

用户要求一个通用 render function 类型，由用户提供 doc 级、stroke 级 overwrite，
减少 Lua 中层层嵌套的函数定义。

后续实现：使用可平铺、可复用的函数表达图构造逻辑，通过作用域上下文提供差异。
`RenderFunction(ctx) → RenderGraph` 是当前讨论中的概念签名；完整字段、返回值和安装语法尚未定稿。
不要把助手示例中的具体 `overwrite = {doc=..., stroke=...}` 表结构当成已确认 API。

### 4. doc 的最终编辑目标可以显式设置，或交给 GUI

最新用户修正：DocContext 也提供 set_target；需要用户选择时，脚本设置 GUI_SELECT。
这替代此前“doc target 只能由 Rust 选择、脚本只读”的理解。

- doc.set_target(B)：显式指定最终编辑资源 B。
- doc.set_target(GUI_SELECT)：由 Rust GUI 的 resource 表解析最终编辑资源。
- stroke.set_target(D)：绑定本次工具操作的资源，例如临时 D。

显式指定与 GUI 选择是两个可选来源。进入 stroke 时使用已经解析的最终目标；
GUI_SELECT 不作为资源传给图节点或 GPU IR。同一个 stroke function 仍可用于不同最终目标。

### 5. 提供真实的临时 resource，不预先收窄为固定 Pigment 流程

用户指出：所需能力是 stroke 级临时 resource，并能指定它作为操作目标。
此前把 D 变成 Rust 预设的 `paint` 输入，再由固定 `pigment(D,color,opacity)` 解释，丢失了表达能力。

后续实现：脚本能创建真实资源并将其放入自定义编辑图；资源数量、用途和数据解释由图及工具决定。
颜色、覆盖率、量累积等算法可以组合使用，不作为通用临时资源的内置含义。
这条决定不等于要求立即删除当前实现中的同名算子，而是规定新接口不能被该专用流程限制。

### 6. 通用 resource 创建与作用域内目标绑定分开

用户给出的接口形式：

```lua
local D = ctx:resource {
    size = ctx.target_size,
    initial = "clear",
}
ctx.set_target(D)
```

创建接口只描述资源本身。目标身份通过上下文操作建立，不写入
`resource { paint_target = true }` 这样的通用资源签名。

后续实现：保留“创建对象”和“在当前操作中赋予角色”的分离。
stroke 临时资源的生命周期由所属作用域管理，不通过 paint 专用字段定义。
上面的冒号/点号沿用用户示例；最终 Lua 绑定实现时需明确调用约定。

### 7. 工具不全是 paint

用户明确：不是所有工具都是 paint。

后续实现：工具目标与资源接口使用通用语义；stamp、dab、颜料累积属于绘画工具的能力。
不要要求所有工具都生成 stamp 或采用颜料模型。当前 stroke 上下文可以提供 set_target；
其他工具是否复用该上下文、是否需要另一种交互作用域，留待工具组件设计。

### 8. 通过具体公共逻辑整理组件

用户要求主动提出组件间可抽取的逻辑并解释收益；先提交基线，再逐组件整理并拆分 crate。
后续设计需给出具体的数据、操作及上下层调用例子，检查语义闭环，而不只列“暴露/隐藏”原则。
基线提交为 `f70dae1`；crate 拆分已获得这轮整理任务的授权。

### 9. dab overwrite 使用不同的函数类型

用户新增 dab 级 overwrite，其输入是本次 dab 的 input，返回 draw_stamp 等绘制操作的列表。
doc/stroke 两级继续共用 render function；dab 不被强行套入同一构图函数类型。

概念签名：

```text
doc / stroke: RenderFunction(Context) → RenderGraph
dab:          DabFunction(DabInput) → [DrawOperation]
```

用户示例按 Lua table 调用形式整理如下，具体注册语法尚未确定：

```lua
local function on_dab(input)
    return {
        draw_stamp {
            pos = input.pos,
            image = round_tip,
            scale = 1,
            render_ctx = render_ctx {
                mode = normal,
                opacity = 1,
            },
        },
    }
end
```

draw_stamp 构造供本次返回的绘制操作描述，实际执行由上层接收列表后组织。
操作目标沿用 stroke 上下文的 set_target 绑定；该例没有重新选择最终编辑资源。
列表中操作按顺序应用；同次 dab 的源读取时机、反馈隔离和失败处理仍需上层执行契约明确。

### 10. 共享 render context，保留 draw_stamp 与 over 的独立操作

用户明确：draw_stamp 复用 render context，但不复用 over；两者即使表达相同合成效果，
其实现也可能采用不同优化，当前不把识别与转换责任压给优化层。

后续实现：共享 mode、opacity 等渲染语义及必要的公共计算；保留 stamp 的局部绘制入口与
图像合成节点入口。不要先把 stamp 展开成整图 over，再要求优化器恢复局部写入。
也不要把“减少重复”理解为所有功能都必须通过同一个高层操作实现。

这里区分两种上下文：

- doc/stroke 的作用域上下文 ctx：提供资源创建、目标绑定等能力。
- 操作使用的 render context（示例 render_ctx）：携带 mode、opacity 等渲染配置，可被不同操作复用。

本次没有确定二者的具体 Rust 类型或继承关系；文档按职责区分，避免同名导致混用。
本例 opacity 属于这次 draw_stamp 的渲染配置，不自动变成整笔最终合成的不透明度。

### 11. doc / stroke 分别携带 tool 和 target

用户明确两个作用域都提供 tool、target 信息，tool 连接到下一层函数：

| 作用域 | tool | target |
| --- | --- | --- |
| doc | stroke level function，或显式 GUI_SELECT | Resource 或 GUI_SELECT；通过 doc.set_target 设置 |
| stroke | on_dab function | 本次操作绑定的资源，例如通过 ctx.set_target(D) 选定的临时 D |

这给出了函数关联关系：doc.tool 选择构造临时编辑图的函数，stroke.tool 选择产生逐 dab 操作的函数。
函数可在 Lua 中平铺定义，再建立关联；不需要通过嵌套定义捕获下一层函数。
tool/target 属于作用域信息，不加入通用 resource 的创建参数，也不进入 GPU IR。
精确的字段访问与设置语法仍未定稿，不能从概念表推导出已确认的 set_tool API。

### 12. doc.tool 支持显式 GUI_SELECT

GUI_SELECT 表示把 doc.tool 的具体选择交给 GUI，解析结果是 stroke level function。
它是选择方式，不是一个可调用的 stroke function，也不作为 GPU 操作。
用户明确 GUI 尚未设计完成，对应 resource 表，而非直接在画布上选择。
后续例子应从 resource 表中的选择状态描述交互，不默认使用画布命中来选资源/工具。

resource 表项怎样关联到 stroke function、tool 与 target 的选择是否联动、没有选择时如何处理，
仍待 GUI 设计明确。后续用户又确认 doc.target 也支持 GUI_SELECT。stroke.tool / stroke.target 暂未扩展该选择方式。

### 13. 顺序合成接口替代层层嵌套的 over 写法

用户要求：

```text
Image = ImageGraph | Resource
series_render([(Image, RenderContext)]) → ImageGraph
series_render_up2down([(Image, RenderContext)]) → ImageGraph
```

列表每项同时携带图像与本项的 render context，允许 Resource 与 ImageGraph 混排。
采用与 up2down 相对的顺序约定：series_render 从下到上；series_render_up2down 从上到下。
两个函数的关系为：

```text
series_render_up2down(entries) = series_render(reverse(entries))
```

反转的是完整的 (Image, render_ctx) 对，配置始终跟随对应图像。
这定义同一视觉叠放结果，不表示逆向执行混合公式，也不改变各图像自身的图结构。
嵌套 ImageGraph 作为完整输入处理，不能展平后改变组级 opacity 等语义。

Lua 表形式的示例：

```lua
local function render_doc(ctx)
    ctx.set_target(GUI_SELECT) -- 也可以显式指定 B
    ctx.set_tool(GUI_SELECT)   -- 也可以指定 stroke function

    return series_render {
        { A, render_ctx { mode = normal, opacity = 1 } },
        { B, render_ctx { mode = normal, opacity = 1 } },
        { C, render_ctx { mode = normal, opacity = 0.5 } },
    }
end
```

同一结果的 up2down 列表为 C、B、A，且 C 的 opacity 仍为 0.5。
该接口是面向脚本的顺序合成表达；draw_stamp 继续保留独立入口，复用 render context。
输出画布边界、初始底图、空列表行为和首项 context 的精确应用规则留待合成契约确定，
不能直接沿用旧 over 的 bottom 尺寸规则而让两种列表方向产生不同边界。

## 从这些修正提炼的设计倾向

以下是对上述决定的归纳，用来指导设计，不额外规定尚未讨论的 API：

- 通用对象保持简单，角色和生命周期由使用它的上下文赋予。
- 显式绑定与 GUI 选择通过上下文统一表达；GUI_SELECT 委托交互层解析，不让图节点处理 GUI 状态。
- 可组合的资源和图优先于某种预设绘画流程。
- 底层提供明确操作，上层组合出快照、历史、笔触等策略。
- 相同职责使用同一函数类型（doc/stroke）；不同职责保留不同类型（dab 返回绘制操作列表）。
- 共享配置与语义，同时允许独立的执行入口，保留直接优化局部操作的空间。
- 设计要从完整例子检查数据来源、目标绑定和生命周期，及时修正放错层的概念。

## 尚未决定的接口细节

- doc/stroke/dab overwrite 的注册、缺省行为、组合顺序及重载规则；doc.tool 与 stroke.tool 已确定下一层函数类型。
- resource 表到 stroke function 的关联、GUI_SELECT 的解析时机与未选择行为、工具/目标选择是否联动。
- dab input 的完整字段、绘制操作集合、源读取时机与执行失败契约。
- render context 的完整字段、默认值与各操作的具体数值契约。
- render function 的精确参数/返回类型，以及参数更新是否需要重建图。
- set_target 是否允许一作用域内多次调用、是否支持多个目标，以及目标映射规则。
- 非绘画工具的交互作用域与输入契约。
- series_render 的输出边界、初始底图、空列表与首项 context 语义。

这些问题后续按组件设计，不把此前助手提出的具体方案自动升级为用户决定。

### 14. 单一 Vulkan 执行实现，测试体系单独设计

用户明确要求删除所有 CPU 执行器代码；后续由用户另行构造测试系统。
不维护一份 CPU 渲染参考实现，也不将同一作者编写的双实现输出一致作为正确性依据。
本轮新增的 Lua 契约测试已撤回；组件实现期间不顺带扩张永久测试集。
主机像素数据只用于资源初始化、上传、读回和文件 I/O，不执行图像图或笔触计算。

### 15. 以文件夹作为编辑器工作区

用户要求以文件夹打开工作区。后续第 18 条将入口改为 `glaphica.yaml` 的 `script.main`；空文件夹初始化该配置与 `scripts/main.lua`，非空文件夹缺少配置时报错。路径相对工作区根目录。

### 16. 绘画输入可被 Lua 感知

用户要求 Lua 感知速度与压感，测试设备为 Linux Wayland 下的 XP-Pen Artist Pro 24 Gen2，并明确认可升级 winit。已采用 0.31.0-beta.4 的统一指针接口。
本轮实现将 pressure、speed 作为输入信息，响应曲线仍由 Lua 控制；具体单位、缺失值和插值规则见 [Lua API](lua-api.md#绘画输入)。这些规则是本轮实现契约，尚未经过实机笔感确认。

### 17. Rust 绘制接口接受零半径

用户明确零半径在压感和插值等场景下是必要的合法输入。Rust 将它视为空绘制，保留笔触状态；不要求 Lua 特判或钳制为正数。负半径和非有限值仍非法。

### 18. Rust 管理持久资源，Lua 按名称引用

用户确认工作区提供 `glaphica.yaml`：`script.main` 指定 Lua 入口，`resources` 将字符串名称映射到文件或纯色初始化声明。Rust 二进制提供 list-resources、create-resource、delete-resource，GUI 资源管理暂缓。脚本只引用已有持久资源；stroke 级临时资源仍由上下文创建。

用户特别明确：配置中的 solid 逻辑等价于创建一个真实纯色资源，可以作为编辑目标；Lua solid 是渲染占位节点，无需具备编辑目标身份。空工作区不隐式创建画布，初始化资源表为空。

当前实现细节：编辑后的配置 solid 保存为 EXR 并改写对应配置项；delete-resource 解除登记但保留文件。脚本候选失败不发布，资源身份不随 Lua 图结构变化；配置所有权按后续第 19 条执行。这些是实现契约，不额外推导为用户对后续 GUI 或迁移交互的决定。

### 19. Glaphica 独占配置变更，资源显式读写同步

用户指出内存/显存提交与磁盘保存天然不同步，并明确配置变更应由 Glaphica 独占，不依赖外部编辑 glaphica.yaml 的热加载。GUI 管理后续实现，当前提供 write resource 与 read resource 两个命令，显式同步磁盘和运行时资源。用户随后提出启动时使用 glaphica.yaml.lock。

当前实现契约：编辑器持有会话级操作系统文件锁，锁文件名为 glaphica.yaml.lock；退出或崩溃释放占用。配置启动时接受，此后不热加载；Lua 入口文件仍可热加载。命令语法为 `write 名称` / `read 名称`，通过 Unix socket 交给拥有显存的进程。write 强制写出指定提交版本；read 按会话来源读取，尺寸不匹配时报错，成功替换可撤销。笔触期间拒绝同步操作。create/delete 目录命令暂在编辑器关闭时执行。这些具体时机、历史和 IPC 细节属于实现选择，后续 GUI 可据此继续设计。

### 20. GUI 使用 egui，由 Lua 以 instance mode 操作

用户指定 egui 作为 GUI 底层，由 Lua 以 instance mode 操作界面。Lua 负责面板组织、临时交互状态和工作流，支持保存脚本后热重载。Rust 提供少量扁平的立即模式原语，以返回值报告交互，以 begin/end 表达容器，以可选 opts 表承载次要属性。布局便利函数留在 Lua；控件接口不跨 FFI 调用 Lua 闭包，也不向脚本暴露 Builder 链或保留式控件句柄。主题、字体、DPI、停靠机制和高密度交互控件由 Rust 负责。具体原语集合、只读数据接口和两类脚本的加载关系仍待设计。

### 21. UI 列表按可见区读取，搜索由 Rust 执行

普通列表每帧获取过滤后的行数，再按虚拟滚动给出的范围读取行数据。Lua 面板持有搜索词，Rust 执行匹配，可在宿主内部缓存匹配结果。普通面板无需保留目录副本或接收增量补丁。少数需要跨帧复用派生计算的脚本可读取单调递增的 revision；命令及撤销、重做使版本前进，脚本在版本变化后整体重建。具体函数签名和缓存实现待定。

### 22. Interface 按需扩展，Core 独立于 UI 状态

Interface 依赖 Core 的领域查询与操作。实现具体调用时先复用已有入口；确实缺少能力时，在拥有该数据或操作的层补最小接口。搜索词、显示顺序、可见区及面板高亮属于界面；即便筛选用 Rust 执行，其结果缓存也归 Interface。Core 接收已解析的资源身份和操作参数，持有编辑所需的领域状态。

### 23. 原生角色创作验收（2026-12-08）

用户确认：**无需兼容 Cubism；同一软件内完成材质绘制、眨眼和三维转头**。认可工作区 Lua 插件可组合笔刷、图像图、建模操作和面板，支持热重载而不开放任意系统命令。该决定明确本轮验收作品，不代表完整产品范围或所有首发设备已经确认。

本版实现选择（不是额外的用户约束）：两个关键形插值后，按顶点深度绕舞台中心的 Y/X 轴旋转并正交投影。层叠顺序由作者决定；这不是封闭三维表面，也不是物理模拟。示例、参数范围和原生文件布局见[角色工作室](puppet-studio.md)。
