# Atelier · Linux 窗口验收

**通过：从空工程画一只眼睛并做出眨眼，也能在 Lumen 中给手绘的新材质做关键形，保存后换进程继续编辑。** 以下是实际窗口输入，不是 `--demo`、离屏 UI 或直接调用 App 方法。

## 复现

```sh
cargo build --release -p glaphica
work=$(mktemp -d)
cp -a glaphica/examples/lumen "$work/lumen"
target/release/glaphica "$work/lumen"
# 测空项目时另开：target/release/glaphica --new-puppet "$work/eye" --size 128x128
```

1. **预览示例。** 在 Preview 依次选 Blink、Look left、Look right，再拖动头部、Reset pose。闭眼只改变两眼所在的区域；转头时脸、发和饰物相对背景移动；重置后与起点逐像素相同。[最终发布版首帧](lumen-studio.png)
2. **手绘并建模。** 在 Paint → New 新建 `Comet`，用金色 Ink 在右上方画四角星，再用 Moth dust 点尾迹。撤销使画板恢复绘前，重做恢复星形。进入 Mesh → Closed，把右边中点从 `(320,160)` 拖到 `(285.2,180.8)`；Open 点不变，一次撤销/重做覆盖整次拖动。[实拖后的关键形](comet-keyframe.png) 在 Preview → Blink 中，编辑前后有 7,003 个画板像素不同，均在彗星区域；Hide 新层与未编辑的闭眼示例完全相同，Show 则恢复。
3. **检验模块热加载而非仅看日志。** 回到 Paint，保持选中 Comet / Moth dust 和金色色板。在仍未保存的副本中，使 [Moth dust 模块](../../../glaphica/examples/lumen/scripts/mothdust.lua) 第一行产生语法错误；窗口标题提示 `previous version active`，现有画面未动，仍可用旧工具点出金色斑点。修复语法，将 `pigment` 的颜色参数改为 `{0,1,1,1}`。不按 R、不重启、不改金色色板，随后画出的新尾迹出现青色；原星形仍在，同一 PID。
4. **存盘重开。** 设置 Blink 100%、Yaw 18°、Pitch 5°，Ctrl+S 保存、S 导出 PNG，关闭后重开同一副本再按 S。[新进程的预览](comet-reopen.png) 两次 320×320 PNG 的 SHA-256 同为 `dbcf5f965bc7f330f35c2bd39324e164b5bf9d562eb7c020618abc97f414bcb7`。新层是独立透明 EXR（8 位解码后 404 / 102,400 像素的 alpha 非零）；12 个部件、关键形和姿态仍在，原来的 11 个材质没有改写。

## 不依赖样例的对照

在 `--new-puppet` 的透明 Artwork 上用 Ink 画眼线、眼白、虹膜和高光；没有导入图片。在 Mesh → Shape tools 点 **Build closed lid from open**，再在 Preview 设置 Blink 为 0%、50%、100% 并分别按 S。导出图中可见高度依次为 **26、15、2 像素**（alpha > 16/255）。下图是三次 PNG 导出的同一区域，3 倍最近邻放大，不是预制姿态图。

![手绘眼睛：睁开、半闭、闭合](hand-painted-blink.png)

另在 Lumen 的 Eye.L 上实测 Lua **Sculpt depth**：拖动第 8 个点，两个端点 Z 各增加 28、XY 均未动；Esc 中止不改模型，一次撤销还原整笔。Subdivide 后 63 点 / 96 三角形，Lid assist 仅替换此部件的 63 个 Closed 点；一次撤销恢复整套点。

**环境与边界。** Fedora 44，cargo/rustc 1.100.0，冷缓存普通 `cargo build -p glaphica` 成功。Sway 1.11，独立 `/tmp` runtime，`WLR_BACKENDS=headless`，1440×900@1；通过 Wayland 虚拟指针/键盘发送输入，grim 截取合成器画面。RTX 3090（620.73.04）执行 GUI；RADV 和 llvmpipe 另验 Vulkan 呈现，三者均报告 shaderFloat64。创作/热加载用集成 debug `f5cde238`，重开/空工程/工具用 release `57e10931`，最终 release `78dbec5f` 复验原样例首帧（均为可执行文件 SHA-256 前缀）。仓库内样例 18 个文件前后哈希相同；未接触现有桌面。未验证实体数位笔、多屏/DPI、长期性能或其他平台。
