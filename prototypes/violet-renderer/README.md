# Violet Renderer

Rust + wgpu 离屏建筑预览原型。一次性从本地存档和客户端生成场景后，可执行文件可独立加载场景、解析资源、编辑、换相机和返回 PNG。运行时无需浏览器、Node、窗口或地图服务。

[真实存档测量与画面对照](bench/real-world.md) · [基准方法](bench/README.md) · [旧版纯色基准](bench/measurements.md)

## 构建和出图

在本目录使用 PowerShell 7 运行。已验证 Windows、rustup 的 stable-x86_64-pc-windows-gnu、MinGW-w64 和 Vulkan。依赖由 Cargo.lock 锁定。

```powershell
cargo build --release --locked
cargo test --release --locked
$exe = '.\target\release\violet-renderer.exe'
# 只给 --jar 可单独生成有真实材质的 tower，--save 用于指定本次测量的 Surv#Vanilla 存档。
node --conditions=development --import tsx bench/prepare.ts --jar $clientJar --save $saveDirectory
& $exe --scene results/fixtures/real --gpu intel --output building.png
& $exe --scene results/fixtures/real --gpu nvidia --angle 0.78 --tick 13 --output rotated.png
& $exe --scene results/fixtures/tower --camera '{"eye":[32,120,32],"target":[32,22,32],"orthoHeight":80}' --output top.png
& $exe --scene results/fixtures/real --relight --sky-darken 0.08 --ambient 0.08 --output night.png
```

上面的两个路径变量分别指向 Minecraft 26.1.2 客户端 JAR 和存档根目录。提取器使用仓库的工作区依赖，只读源文件，输出写到被 Git 忽略的 results/fixtures。真实样本的版本、坐标、取景和编辑在 [prepare.ts](bench/prepare.ts) 定义。该脚本用于重现实验，其他建筑可以直接提供下述场景数据。仅有 MinGW 链接器时，可用 `rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal --component rustfmt,clippy` 和本目录的 `rustup override set stable-x86_64-pc-windows-gnu`。

未指定场景时查找当前目录下的 results/fixtures/tower。没有准备材质时，打印提示并使用内置的两色回归样本。可用 `--synthetic` 显式选择它。Windows 默认 Vulkan，支持 `--backend dx12`，本轮只对 Vulkan 做了性能验证。GPU 选择支持 auto、intel、nvidia 或显卡名片段。透明合成需要 RGBA32F 混合。

## 数据与资源

- **scene.json** 使用项目的原始 AssetBundle、blockInfo、atlas、textureHasAlpha，另含 palette（索引 0 为空气）、biomes（已解析的群系颜色）、对齐 16 的 XYZ origin 与 size、camera。blockEntities 和 entities 可附 id、position、yaw、data。离线提取器只导出定位与注册所需的基础字段，不导出背包等 NBT 内容。场景可省略测试专用的 patch 和 brush。
- **cells.bin** 每格四字节，顺序为小端 u16 调色板索引、u8 群系索引、天空光高四位与方块光低四位。局部坐标按 `x + sizeX * (z + sizeZ * y)` 排列。裁剪框外按空气和满天空光处理。
- **atlas.png** 为 RGBA8 图集。资源目录通过 `--pack DIR` 在 Rust 中覆盖，支持包根目录或 assets 目录，可重复传入，后者优先。支持 blockstates、models、纹理、png.mcmeta 和 violet_map/renderers.json。按可达依赖加载，复用未替换的图块。目录模式不直接读 ZIP 或 JAR。方块元数据与群系颜色来自场景。
- **光照** 默认保留存档光照，missingLight 用 [cx,cz,缺天空光,缺方块光] 指定要补算的通道。默认编辑只更新几何和顶点采样。开启 `--relight` 后，初始重算全部列，编辑后重算受影响的列并对亮度逐格差分。传播范围与项目 computeColumnLight 一致，止于区块边缘，裁剪与列边界可能产生亮度差。

## 连续预览

省略 `--output` 后首行 JSON 包含 first 和 stats，后续从标准输入逐行读取命令。返回 mode、dirty、times 和 output。dirty 是重建区段数，output 是 PNG data URL。请求错误返回 error 并保留已有编辑。关闭标准输入退出。

```jsonl
{"mode":"view","angle":0.78}
{"mode":"set","changes":[[-51,92,93,0]]}
{"mode":"view","tick":13,"skyDarken":0.08,"ambient":0.08}
{"mode":"view","camera":{"eye":[-22,114,159],"target":[-66,81,75],"fov":43}}
{"mode":"full","toggle":false}
```

每条命令独立指定相机、亮度和动画帧，世界编辑会保留。angle 以弧度计，0.6 对应场景初始视角。可直接给出 eye、target、可选 up 和垂直 fov（默认 45 度），或用 orthoHeight 取代 fov。近远裁剪面为 0.1 和 500。tick 为非负整数，20 tick 为一秒。skyDarken 和 ambient 均在 0 到 1 之间，默认 1 和 0.18。

set 使用绝对坐标 [x,y,z,paletteIndex]。整批验证后应用，重复位置取最后一次。patch、column、brush 在预设目标和场景初值之间切换。full 默认只重建，指定 toggle 为 true 时同时切换 patch。encode 为 false 会执行 GPU 回读，跳过 PNG 和像素传输。

## 职责划分

- [pack](src/pack.rs)、[atlas](src/atlas.rs)、[model](src/model.rs) 和 [instances](src/instances.rs) 解析目录叠加、纹理动画、模型继承、变体权重、multipart、旋转、uvlock 与注册模型。
- [scene](src/scene.rs)、[light](src/light.rs)、[world](src/world.rs) 和 [mesher](src/mesher.rs) 处理状态与群系染色、列光照、邻域采样、AO、面覆盖、含水与流体、贪心合并和可见性。多个脏区段通过 Rayon 并行生成，摄像机变化不重建网格。
- [gpu](src/gpu.rs) 使用 24 字节顶点、共享索引和常驻区段缓冲。[WGSL](src/oit.wgsl) 解包位置、选动画帧、平铺采样、裁剪透明像素、合成天空与方块光，再执行[项目的 16 桶透明合成](../../docs/transparency.md)。每帧仍会绘制并回读全图。
