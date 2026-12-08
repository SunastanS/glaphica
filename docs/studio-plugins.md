# 原生工作室 Lua 插件 · Studio plugins

从一个可编辑的工程开始 / Start with an editable project:

```sh
cargo run -p glaphica -- --new-puppet /tmp/my-puppet
```

可直接复制的原版模板 / Exact templates: [document](../glaphica/src/studio/document.lua) · [brushes](../glaphica/src/studio/brushes.lua) · [panel](../glaphica/src/studio/panel.lua) · [poses](../glaphica/src/studio/poses.lua)。新工程已包含这些脚本；它们不是 Rust 中固定的工具或布局。

### 模块与热加载 · Modules and reloads

在**关闭工作区后**给配置的 `script.modules` 添加别名，保留已有的 `model` 和 `resources`。路径相对于工程根目录。/ Register aliases while the editor is closed. Keep the existing model and resource declarations:

```yaml
script:
  main: scripts/document.lua
  ui: scripts/panel.lua
  modules:
    brushes: scripts/brushes.lua
    poses: scripts/poses.lua
    paper: scripts/paper.lua
```

`require('paper')` 只按别名查表，不搜索目录、包或动态库。原生模型工程省略 `brushes` / `poses` 项时使用内置版本；登记同名路径即可替换。入口和已登记模块的**源码**支持热加载；改别名或路径要重开工程。/ Only named sources can be required. Edit their Lua text to reload; reopen after changing the manifest.

- 文档 VM：入口返回 `function(ctx) -> Image`；插件可提供笔刷、构图函数。`model_image()` 仅在原生模型文档构图期间有效，返回含当前姿态、材质资源与网格映射的图，**不是烘焙位图**。无模型时调用会报错。/ The document VM builds graphs. The injected model is a composable graph with paintable resource identities intact.
- 面板 VM：入口返回 `function(ui, view)`，或带 `draw`、`pointer` 的表（见下）。`view` 是只读数据，回调返回命令列表请求修改。不传递 Lua UserData、闭包或全局变量到另一个 VM。/ The panel VM draws widgets and returns edits; it has no graph constructors. `view.target` is the resolved paint material (or `nil`); `view.can_select_target` / `view.can_select_tool` distinguish GUI selection from an explicit binding. Share pure Lua code, not mutable state between VMs.
- 模块被请求时才运行，`...` 为别名；每个 VM 实例按名缓存首个返回值（含 `false`；无返回值或 `nil` 记作 `true`）。未知别名、循环依赖、语法及运行错误可见；失败不记作成功。新 VM 有新缓存。/ Require at the top of the entry to catch errors while loading. Rig/pose rebuilds can rerun the document: keep initialization cheap and don't store artwork there.

### 构图与笔刷 · Compose a graph and add a brush

`scripts/paper.lua` 返回可复用的构图函数。/ A graph plugin, not a second renderer:

```lua
local over = render_ctx {}
return function(subject, width, height)
    local sheet = solid(width, height, {0.91, 0.88, 0.80, 1})
    return series_render {{sheet, over}, {subject, over}}
end
```

将文档入口替换为下例（新建工程舞台为 384×384）；纸色只出现在显示图中，不写入材质。/ Replace the document entry. The backing sheet affects the display, not the saved paint:

```lua
local brushes, paper = require('brushes'), require('paper')
local wash = brushes.paint {radius = 14, hardness = 0.25, flow = 0.32}

return function(ctx)
    brushes.register(ctx)            -- Ink, Eraser, Soft
    ctx.tools['Gouache'] = wash
    ctx.set_tool(GUI_SELECT)
    ctx.set_target(GUI_SELECT)
    return paper(model_image(), 384, 384)
end
```

默认入口直接 `return model_image()`。保留舞台坐标可使网格编辑手柄对齐；包装颜色/合成是安全的，另加几何变换虽能映射笔触，但原生手柄仍在模型坐标。/ Keep stage coordinates for mesh editing: extra display warps can map paint, but do not move the native handles.

`Ink` 是初始选择；笔刷可自行替换。大小控件是 `ctx.radius_scale` 倍率，不是绝对像素。以上笔刷用 `sqrt(pressure)` 调节半径、`pressure` 调节流量，鼠标按 1 处理，零压不落墨；Eraser 擦除透明度，Soft 可定时叠色。/ A tool is just a stroke function. To change more than the preset, supply your own temporary resources, stroke graph and per-dab commands: [Lua drawing API](lua-api.md). Lumen 的 [Moth dust 笔刷](../glaphica/examples/lumen/scripts/mothdust.lua)和[注册入口](../glaphica/examples/lumen/scripts/document.lua)是可直接运行的四点星尘示例。

### 面板命令 · A modeling panel action

可把这段插入面板 `function(ui, view)` 的绘制逻辑。每次点击才发命令，空帧不编辑模型。/ Add this button inside the panel callback. Return a **list** of commands only on interaction:

```lua
if ui:button('Three-quarter portrait') then
    return {
        {op = 'mode', value = 'Preview'},
        {op = 'pose', blink = 0.25, yaw = 20, pitch = -5},
    }
end
```

`blink` 为 0..1，`yaw` / `pitch` 是度（±45 / ±30）。选中部件时，`{op='vertex', index=i, closed=false, point={x,y,z}}` 修改一个顶点；`{op='key', closed=true, points={{x,y,z}, ...}}` 用完整、有序的顶点列表替换一个关键形，作为**一次撤销**。Lua 顶点从 1 开始，`closed=true` 选择闭眼关键形。/ Use `vertex` for one handle, `key` for an entire key shape. Rust owns validation, model history and disk operations. The [poses module](../glaphica/src/studio/poses.lua) supplies `lid_from_open(view)`: it preserves X/Z, compresses the open shape vertically and returns one closed-key edit. Its caller is an ordinary button in the [panel](../glaphica/src/studio/panel.lua).

自定义画布交互可用下面这个最小面板入口；它复用 `poses` 的深度雕刻工具。/ To arm a canvas tool, return a table instead of just the draw function:

```lua
local poses = require('poses')
return {
    draw = function(ui, view)
        if ui:button('Sculpt depth') then
            return {{op = 'tool', value = 'Sculpt depth'}}
        end
    end,
    pointer = function(event, view)
        return poses.on_pointer(view.tool, event, view)
    end,
}
```

`view.mode == 'Tool'` 时，`event.phase` 为 `begin` / `move` / `end` / `cancel`，`event.pos` 为舞台坐标，`event.pressure` 无压感时为 `nil`。Lua 可在 `begin` 记录基准，按位移生成编辑列表。手势只允许 `key`、`vertex`、`pose`、`pivot` 和只选中顶点的 `{op='pick_vertex', index=1}`，不能存盘或切换工具。/ Return edits relative to the gesture start. The host batches each event, makes one undo step for the entire gesture, and cancels on error, Esc or focus loss.

**执行边界 / Limits.** 两个 VM 都无 `io`、`os`、`package`、`debug`、`loadfile`、`dofile`；只装载文本，不支持 Lua 表终结器。`print` 仅作终端调试（每 VM 32 次，每次至多 8 项 × 64 字节）。每个包含模块的入口，连同别名与模块源码合计不超过 1 MiB / 128 个模块。Both VMs have a 32 MiB Lua heap limit and an instruction budget (about one million Lua instructions per host update, not a wall-clock guarantee). Avoid expensive initialization, long string operations and busy loops on the UI thread.
