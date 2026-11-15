# GPU IR：有序资源操作协议

状态：修订设计，尚未实现。依据 [抽象层与概念清单](abstraction-layers.md)。
本版替代先前“不可变值 + Map + Preserve”的草案。实现基线仍为 `f70dae1`。

## 1. 边界

IR 表达在 GPU 资源上执行哪些操作、访问哪些区域、使用哪个 kernel 和参数。
它没有笔触、dab、绘画目标、快照、版本、预览或撤销概念。调用时机与读写隔离策略由 Lua / render graph 决定。
同一资源允许连续更新。保留内容通过显式 Copy 表达，IR 不隐式生成快照或新版本。

## 2. 数据与操作

以下是协议记法，字段由 Builder 检查后形成封闭命令序列。

```text
ImageDesc = { extent: [u32;2], format: Rgba32Float | Rgba8 }
DataDesc  = { words: u32 }
Rect      = { x0,y0,x1,y1 }                 // 半开，完整图像坐标
Scalar    = U32 | I32 | F32Bits | F64Bits

ImageRef, DataRef                          // 程序中的资源对象引用，不是内容版本
ImageDecl = Local(ImageDesc) | External(slot, ImageDesc)
DataDecl  = Local(DataDesc)  | External(slot, DataDesc)

Command =
    AllocateImage(local_ref)
  | AllocateData(local_ref)
  | ClearImage { dst, region, texel }
  | UploadImage { dst, region, owned_texels }
  | UploadData { dst, offset_words, owned_words }
  | CopyImage { src, src_region, dst, dst_origin }
  | CopyData { src, src_offset, dst, dst_offset, word_count }
  | Render { kernel, inputs, params, dst, region }

Program = { image_declarations, data_declarations, kernel_signatures,
            commands: [Command], retain: [local_ref] }
```

Local 对象在 Allocate 后存在，初始内容未定义；初始化必须由 Clear、Upload、Copy 或完整覆盖的 Render 表达。
External 绑定已经存在的对象，可以读也可以写。retain 让局部分配在提交后由上层继续持有，
不代表发布图像版本。外部对象始终由调用者持有。指令引用的对象在 GPU 完成前由 context 保活。

图像格式只规定数据表示：Rgba32Float 为四个 binary32 通道，Rgba8 为 RGBA 四字节。
不隐含预乘、sRGB、HALF 量化。Data 是 u32 序列，布局由 kernel 定义。
资源句柄 clone 指向同一对象，后续写入对所有别名可见；需要保留内容必须由上层安排独立存储。

## 3. 区域复制

对 `CopyImage(src, S, dst, O)`，S 的宽高为 w、h：

```text
dst[O.x+x, O.y+y] = src[S.x0+x, S.y0+y]   0 <= x < w, 0 <= y < h
```

- 源与目标格式相同，逐 bit 复制，不做缩放、过滤、色彩转换或量化。
- 源矩形、目标平移后的矩形都必须在各自边界内，不静默裁剪。
- 目标矩形之外完全不变；空矩形为 no-op。
- 同一底层对象的同区域复制为 no-op；非重叠区域允许复制；其他重叠复制拒绝。
  需要重叠搬移时，上层显式经临时资源中转，IR 不隐式提供 memmove/快照语义。
- CopyData 使用相同规则，单位为 word。
- 复制读取的是命令执行顺序上前序写入后的内容；保存读取时机由上层安排该命令的位置决定。

## 4. 区域渲染与访问模式

```text
KernelSignature {
    inputs: [Image(format) | Data],       // 有序，只读
    params: [ScalarType],
    output: ImageFormat,
    target_access: Write | ReadWritePixel,
    requirements: [Capability]
}
```

Render 把算法结果写入 dst.region，区域外不变；不隐式清零、复制或保留另一份图像。
每个区域内像素有一个 invocation，写满其四通道，坐标为完整目标中的绝对坐标。

- Write：kernel 不读取 dst，每个 invocation 返回完整输出。
- ReadWritePixel：只允许读取并更新 invocation 对应的目标像素；wrapper 读取该像素并交给像素函数，
  不暴露目标的任意索引访问。此模式表达原地逐像素累加，无线程间依赖。
- 普通 inputs 可读取完整图像，包括邻域；各输入在此次 Render 内只读。
- 任意普通 image input 与 dst 指向同一底层对象时拒绝，即使 region 看似不重叠。
  需要从目标做任意位置采样时，上层显式复制所需数据到其他对象，再把它作为输入。
- kernel 不写普通 inputs，不访问其他 invocation 的目标像素，不进行散射写和原子更新。
- 输入尺寸/数据长度由绑定对象提供；scalar 参数类型和顺序固定。缺省 mask 使用独立 kernel 签名或显式常量输入。

ReadWritePixel 是访问权限，不表示旧版本或快照。一次 Render 后，下一次 Render 访问同一对象时
会读取此前写入的内容。IR 不知道这些调用是否属于同一个 dab。

## 5. 初始化、别名与程序有效性

Builder 检查 Allocate 在使用之前、局部引用唯一、格式与参数匹配、区域合法、payload 长度匹配、
大小算术不溢出。已知局部别名在此检查；External slot 的实际别名在 context 绑定时按对象身份检查。
空 region 不执行 kernel，也不初始化任何像素。

操作读取范围必须已初始化：Copy 读取源 region，ReadWritePixel 读取目标 region；
普通 image/data input 按整个对象可读检查，v1 不声明 kernel 的更小读集。
可以仅复制部分源数据，但作为完整普通输入前其余部分也必须有定义（例如先 Clear）。
上层负责证明部分输入的零填充满足算法采样需求；context 不根据写 region 推导读范围。

IR Builder 跟踪程序内已定义区域；context 跟踪外部对象已被接受的指令所定义的区域。
同一 context 的提交按调用顺序串行受理，后续命令继承先前操作的完成依赖。
初始化记录描述哪些地址可读，不描述哪个像素属于哪个业务状态或版本。

同一对象绑定到多个 slot 时视为同一对象，不能用不同 slot 绕过读写冲突检查。
内存复用只能发生在对象不再被任何后续操作、保留句柄或在途命令使用后。

## 6. kernel 与执行后端

节点提供 kernel，context 注册工程构建的 SPIR-V 与签名/ABI 信息。新增节点不增加 IR 业务 opcode。
上层 draw_stamp 和 over 复用渲染配置，但可选择各自的 kernel 与区域计算路径；IR 不要求先把
stamp 改写为 over，也不承担把整图合成识别为局部绘制的优化。
物理绑定、参数对齐、pipeline、local size 留在 kernel artifact 与 context 之间；节点只传逻辑参数。
注册检查签名、绑定访问模式、参数布局与能力要求。受控 kernel 模板落实 Write/ReadWritePixel
访问范围；任意外部 shader 不作为本版脚本接口。纯算法、采样和量化由节点/kernel 契约负责。

context 根据资源访问建立 RAW、WAR、WAW 同步，包括跨提交的访问；同 queue 顺序仍需正确的 memory barrier。
可以分批编码和提交，必须保持命令间可观察的资源访问顺序。不得把一个实际写入删除为“未 export 的值”，
也不得跨越可观察读取重排写入。

HALF 量化由选择的 kernel 执行，context 不延迟或合并量化。图像的连续/tile 表示由下层实现，
完整图像坐标与跨边界采样效果保持不变。首个 Vulkan 实现可继续采用连续缓冲。

## 7. Context 生命周期与失败

```text
register_kernel(signature, artifact) -> Kernel
submit(program, external_bindings, kernels) -> { retained_handles, completion }
readback(image, region) -> Ticket
present(frame_token, image) -> Outcome
```

- submit 成功表示命令已被队列接受，completion 表示完成。新句柄只是新分配的对象引用。
- 外部对象允许被修改，因此 submit 不提供事务原子性，不承诺失败时对象内容保持原样。
- 结构/绑定校验失败发生在提交前，无该程序的写入。
- 执行器分批后发生错误，已提交部分可能已经修改目标。错误报告提交进度；保守地将本程序全部
  写目标标为内容不可用，阻止后续读取，直到上层重新定义这些区域。已提交工作仍须完成或退役后回收。
- 设备丢失令 context 失效。其他资源错误在安全收尾后允许上层显式重新初始化受影响对象。
- 上层需要事务时，在独立工作资源上操作，成功后切换逻辑绑定；需要历史时保留独立存储。
  context 不替上层创建这些资源，不把句柄 clone 当保存历史。
- readback 在 context 的有序提交入口中安排 image→staging 复制。此前写入对它可见，此后写入
  不改变 staging 已获取的数据；ticket drop 仍等待 GPU 安全退役后回收 staging。
- present 同样捕获的是命令顺序上的读取，context 管理源图读取到复制完成之间的依赖。
  sRGB/背景处理由上层显示 kernel 完成。swapchain acquire、resize、同步对象由 context 管理。

此处的“提交”仅为 GPU 命令提交。应用中的笔触提交与它是两个独立操作。

## 8. 普通操作示例

```text
AllocateImage(X)
ClearImage(X, full, zero)
CopyImage(A, source_rect, X, destination_origin)
Render(kernel_1, inputs=[X,C], dst=Y, region=R)
Render(kernel_2, inputs=[D], dst=Y, region=R2)   // 可原地更新 Y 的对应像素
```

Y 在使用前由 External 绑定或 Allocate 建立；若 kernel_1 使用 Write，它仅定义 R。
若 kernel_2 使用 ReadWritePixel，则 R2 必须已经初始化。
这些命令没有“笔触开始”或“dab”的分界。上层调用它们的完整例子见抽象层文档。

## 9. 本次语义复核

| 情况 | 定义的行为 |
| --- | --- |
| Copy 的源/目标原点不同 | 按平移一一复制，无缩放 |
| 区域外已有内容 | Clear/Upload/Copy/Render 都不修改区域外 |
| 空 region | no-op，不等价于全图 |
| 同对象部分重叠 Copy | 拒绝，由上层显式中转 |
| 两个 slot 实际指向同一对象 | 按真实身份检查别名 |
| 邻域读源就是 dst | 拒绝；上层需要时显式 Copy |
| 连续两次原地像素累加 | 第二次读取第一次写入后的对应像素 |
| 普通 input 只初始化了局部 | 拒绝全图读；先初始化其余部分 |
| 修改后仅 clone 句柄 | 两个句柄观察同一对象，不产生历史 |
| 外部对象写入后程序失败 | 内容可能已变；不宣称事务回滚 |
| 取消上层编辑 | 上层切换绑定/丢弃工作资源；IR 安全完成已有指令 |

此前 `gpu-ir-model-2026-11-08.json` 验证的是已被替代的不可变值草案，不用于本版验收。
本版尚无实现，以上是协议审查结论。
