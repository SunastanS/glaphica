# Glaphica Puppet Studio · 角色工作室

**要完成的作品**：在一个工程里画脸与眼睛，让眼皮从睁到闭，再向左、向上转头。几何修改不会覆盖原画。无需 Cubism 编辑器、模型编译器或网络服务。

已验证的 Linux x86_64 预编译包解压后，在其中运行 `./glaphica examples/lumen` 即可试画，无需安装 Rust。二进制在 Fedora 44 构建（glibc ≥ 2.43）；其他 Linux 版本可用下述命令从源码构建。

## 用 Lumen 试画

从仓库根目录执行。需要 Rust 2024 工具链、C 编译器、Fontconfig 和支持 `shaderFloat64` 的 Vulkan 驱动；窗口需要图形会话。

```sh
cp -r glaphica/examples/lumen /tmp/lumen-study
cargo run --release -p glaphica -- /tmp/lumen-study
```

1. **看材质如何跟随模型**：在 **Paint** 页选 `Eye.L`，选浅色和 `Ink`，用 `[` 缩小笔刷，在虹膜或眼线上点一下。笔触保存到眼睛的原始透明材质，不写进脸、头发或背景。可用 **Soft** 喷涂、**Eraser** 擦除、`Mix color…` 调整颜色与不透明度。鼠标和笔都能操作；压感与速度由 Lua 工具决定。
2. **制作眨眼**：切到 **Mesh**，先选 **Open**，再选 **Closed**。拖动选中部件的控制点修改该端点；闭合后重叠的点可重复点选。要为新画的眼睛起步，可以在 **Shape tools → Build closed lid from open** 用 Lua 从睁眼网格生成闭眼关键形，再手工调整。`Subdivide` 把每个三角形分为四份，保留两个端点和 UV；复杂度过高会拒绝，不发布半成品。
3. **制作有深度的转头**：网点的 **Depth Z** 表示离观看者的距离。把鼻子或眼睛中心设得比脸侧更靠前，Open 和 Closed 两个端点可各自调整；`Match depth on the other key` 可复制深度而保留闭眼轮廓。可用 `Edit pivot` 调整统一旋转中心，把脸、眼设为 `Follows head`，把衣领、背景设为 `Fixed layer`。网格编辑总是正面显示，便于定位。也可启用 Mesh 中的 `Sculpt depth`：在控制点附近向上拖会抬高两个关键形的 Z，向下拖则压低；这整个画布工具都由 Lua 实现。
4. **同时预览两个动作**：切到 **Preview**，拖 Blink 到 50%，再水平、垂直拖动画布或动 Yaw / Pitch 滑杆。眼睛、脸和发饰会按深度产生不同位移；自己的笔迹随网格变形。`Space` 或 `Play` 自动演示，停止时恢复手调姿态。切回 Paint 可直接在当前姿态上修画；折叠到零面积或翻转的区域应回到可编辑姿态再画。
5. **保存再打开**：`Ctrl+S` 或 Save 把变更过的材质写成线性预乘 RGBA HALF EXR，同时保存原生模型与手调姿态。关闭后用原目录启动即可接着工作。交互历史只在本次会话内有效；`Ctrl+Z`、`Ctrl+Shift+Z` 或 `Ctrl+Y` 按编辑顺序撤销、重做绘画和模型操作。`Esc` 取消当前手势。

中键平移，滚轮以光标为中心缩放，`F` 重新适配。材质列表按从上到下的显示顺序列出，Raise/Lower 改变绘制顺序，Hide/Show 控制可见性；筛选文本不改变绘画目标。

## 画自己的角色

```sh
cargo run --release -p glaphica -- --new-puppet /tmp/new-character --size 384x384
```

新工程包含一层透明的 `Artwork` 和可直接编辑的 Lua 模板。用 **New** 添加透明部件，或把已有的 PNG 放进工程，再选 **Import**，输入部件名称和相对路径，例如 `incoming/eye.png`。导入时透明度保持独立，PNG 颜色按 sRGB 解释；绘画和网格采样使用线性预乘材质。不读取 PSD、APNG 或 ICC 配置。

每层从 3×3 控制网起步，也能读取自定义 UV/三角拓扑。要画一只会眨的眼睛，推荐单独建立眼部材质（含眼白、虹膜、睫毛），让闭眼关键形收窄眼白，保留一条可见睫毛线。脸本身不需要一起压扁。**Remove** 只把部件从模型移除，不删除材质；New 输入已登记而未绑定的名称会重新使用原画。

**Export** 导出所选部件未变形的透明 PNG；Preview 的 **Export pose** 导出当前渲染结果（不含编辑器界面），`S` 默认写到 `exports/pose.png`。GUI 文件操作均相对于工程，不接受 `..` 或通往工程外部的链接。新建材质会立即登记到项目，模型绑定/移除在 Save 时保存；多文件保存逐个原子替换，不保证跨文件事务。

## 无窗口渲染

```sh
# 静态输出，不改原项目。blink: 0 = 睁、1 = 闭；后两项为角度。
cargo run --release -p glaphica -- /tmp/lumen-study --pose 0.5,30,-8 --headless /tmp/turn.png
# 查看全部 CLI 参数
cargo run --release -p glaphica -- --help
```

不指定 `--pose` 时渲染已保存的姿态；只有 `--save` 才要求持久化。PNG 保留透明度，旧 PPM 路径把透明部分垫为白色。无窗口运行也需要 Vulkan，不需要桌面或字体。

## 工程与扩展边界

[示例配置](../glaphica/examples/lumen/glaphica.yaml)将 `model` 指向[原生模型](../glaphica/examples/lumen/puppet.yaml)，并绑定脚本和纹理。模型版本为 1，`parts` 从底到顶，每个部件通过 `resource` 引用像素；`uv` 的单位为纹理像素，`open`/`closed` 为舞台 XYZ，`triangles` 在模型 YAML 中从 **0** 编号（Lua 控件与命令从 **1** 编号）。X 向右，Y 向下，正 Z 朝观看者。

计算顺序是 **XYZ 关键形线性插值 → 绕公共中心 yaw → pitch → 正交投影 → 按作者指定顺序合成**。角度范围为水平 ±45°、俯仰 ±30°。这是可分层绘画的参数化角色，不会生成不可见背面，也不自动重排衣物遮挡；没有全角度三维拓扑重建、物理、动作时间轴或 Cubism 格式互通。

画笔、图像图、面板和非笔刷画布工具可以由 Lua 模块组合，保存已登记的脚本源码后热加载。[插件指南](studio-plugins.md)及[配套模板](../glaphica/src/studio/panel.lua)演示了文档图和工具 API。插件无任意文件、系统命令、动态库或网络权限。
