# Violet Renderer

设计建筑时可用 [Designer 机位、像素拾取和锚点](designer/spatial.md) 在预览与世界坐标之间转换。下文的独立原生渲染器仍使用 `mode` 协议，设计器使用 `op` 协议。

Rust + wgpu 离屏预览。一个进程从本地 Java 存档和客户端 JAR 直接出 PNG，也可以常驻，按 JSON 命令切换建筑、编辑和换机位。原生程序的构建和运行都无需 Node、npm、浏览器、Java 运行时或地图服务。源码构建使用本仓库的声明式配置，运行时可单独分发可执行文件。

[工作区拆分与浏览器实测](bench/workspace.md) · [Vulkan 启动与常驻切换实测](bench/resident.md) · [直接读档耗时、剔除与兼容性](bench/native.md) · [原 JS 和 Rust 画面对照](bench/real-world.md) · [基准方法](bench/README.md)

## 组件

此目录是可单独复制、构建和测试的 Cargo workspace。Cargo 默认构建核心、GPU 和原生 CLI。

| 目录         | 作用                                                                                              |
| ------------ | ------------------------------------------------------------------------------------------------- |
| `core`       | 原生和 WASM 共用区块、资源、光照、模型、网格、LOD、顶面采样与画笔，无图形依赖                     |
| `data`       | 方块、群系、维度、注册模型与网格契约。原生程序构建时内嵌数据，地图从 `@violet-renderer/data` 读取 |
| `gpu`        | 原生离屏和浏览器画布共用 wgpu 管线与 WGSL                                                         |
| `cli`        | 进程协议、设备选择、常驻缓存、PNG 和性能驱动                                                      |
| `design`     | 只读快照、稀疏图层、三方合并、事务历史、选区和原生画笔                                            |
| `designer`   | Starlark 宿主、可缓存的生成器、JSONL 设计命令和原生增量预览                                       |
| `web`、`npm` | Worker 和 Node 共用 CPU 绑定，主线程通过 `@violet-renderer/wasm/display` 单独加载 GPU 绑定        |
| `viewer`     | 独立查看器和命令面板。启用 `map` feature 时生成流式地图入口                                       |

## 建筑设计命令

[勘察地表与切片](cli/survey.md) · [设计器与事务](designer/README.md) · [画笔](design/brushes.md) · [街区生成实测](bench/design.md) · [材质注册与空闲预览](bench/materials.md) · [建图检查与回读验证](cli/inspect.md) · [导出到新存档](cli/apply.md) · [从体素创建世界并检查悬空结构](cli/volume.md)

`violet-survey` 读取原存档，`violet-designer` 在只读快照上生成、编辑、预览和导出方案，`violet-apply` 只向全新目录导出副本。`violet-inspect` 对快照或施工网格运行结构、通行、净空和回读检查。`violet-volume` 将调色板索引数组直接写入全新的 Java 世界，并逐格回读。用 `cargo build --release --locked -p violet-designer` 单独构建设计器。默认渲染器和浏览器构建无需 Starlark 依赖。

## 从存档出图

在本目录使用 PowerShell 7。`$clientJar` 指向本地客户端 JAR，`$saveDirectory` 指向存档根目录。下例的 [sample-building.json](bench/sample-building.json) 定义了示例存档的测试建筑、机位和两组可逆编辑。更换存档时按实际坐标配置选区。

```powershell
cargo build --release --locked
cargo test --release --locked
$exe = '.\target\release\violet-renderer.exe'
$raw = @('--save', $saveDirectory, '--jar', $clientJar, '--region', 'bench/sample-building.json')
& $exe @raw --gpu intel --output building.png
& $exe @raw --gpu nvidia --angle 0.78 --tick 13 --output rotated.png
& $exe @raw --relight --sky-darken 0.08 --ambient 0.08 --output night.png
& $exe @raw --relight --sun 98,66 --shader shaders/aerial.wgsl --output afternoon.png
& $exe --tower --jar $clientJar --output tower.png

# 可选。仅用 CPU 把原始场景和选用的资源包写到新目录，后续直接使用该快照。
& $exe @raw --prepare results/my-scene
& $exe --scene results/my-scene --output cached.png
```

原生渲染器和设计器预览支持[太阳方位、投影和外部 WGSL](shaders/README.md)。只传 `--sun 98,66` 即可启用方向光和 2048 PCF 阴影。也可单独使用 `--shader`。不带这两个参数时沿用原来的光照和透明合成。

`--region` 接受 JSON 文件。最低配置为 `{"origin":[-96,48,48],"size":[64,64,64]}`。坐标顺序是 XYZ，起点包含在内，终点不含，各分量须对齐 16。可选 camera、patch、brush 和 cardinalLight。下界选区指定 `"cardinalLight":"nether"`，使用下界方向光与默认环境光。选区最多 128 Mi 格，所需内存和 GPU 资源仍取决于实际场景。`--prepare` 不使用 GPU，保留原始光照，不覆盖已有同名文件。直接出图只读输入，缓存仅在进程内生效。

已验证 Windows、stable-x86_64-pc-windows-gnu、MinGW-w64。仅有 MinGW 链接器时，可用 `rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal --component rustfmt,clippy` 和本目录的 `rustup override set stable-x86_64-pc-windows-gnu`。默认 Windows/Linux 走 Vulkan，macOS 走 Metal，Windows 可显式传 `--backend dx12`。GPU 支持 auto、intel、nvidia 或显卡名片段。透明合成要求 RGBA32F 混合，[详见能力表和实测](bench/native.md#兼容性)。

Windows x64 上用 `--gpu intel` 或 `--gpu nvidia` 显式选卡时，CLI 默认尝试限制 Vulkan 驱动发现范围，Intel 路径还会排除 NVIDIA 的 Optimus 与 Present 隐式层。已有 `VK_*` 环境配置、自动选卡、按名称片段选择或指定 `--system-vulkan` 时保留系统发现流程。适配器或设备打开失败也会恢复系统流程并重试。只调整本进程初始化阶段，不修改系统注册表或驱动。详见[适用条件](bench/resident.md)。

## 查看与编辑

在本目录执行以下命令构建独立网页。第一次需要安装 Rust 的 WASM 目标和匹配版本的绑定工具。也可以在地图根目录使用 `pnpm build:viewer` 完成编译与绑定。

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.131 --locked
cargo build --locked --profile wasm -p violet-viewer --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir viewer/site/generated --out-name viewer target/wasm32-unknown-unknown/wasm/violet_viewer.wasm
# 在有 JDK 18+ 的环境中可这样启动本地静态服务器，也可使用现有的 HTTP 服务器。
jwebserver -p 9036 -b 127.0.0.1 -d "$PWD/viewer/site"
```

打开 <http://127.0.0.1:9036/>，可直接试用内置模型，也可多选同一个 `--prepare` 快照的 `scene.json`、`cells.bin`、`atlas.png`。文件在本机读取。拖动旋转，滚轮缩放，通过[画笔命令](cli/brushes.md)填充、挖球、批量操作或撤销，PNG 可直接下载。命令只使用当前场景调色板。编辑留在内存，切换模型会清空历史。原生 CLI 能同时保留多个场景及其编辑。

独立查看器使用 960 × 720 画布，地图随视口调整分辨率。两者均要求 HTTPS 或 localhost 和 WebGPU，需支持四个颜色附件并允许每采样至少 32 字节的颜色输出。支持 `float32-blendable` 时通过 MAX 混合记录深度范围，否则使用存储缓冲区原子操作。浏览器无法取得设备时会提示原因。原生 CLI 不需要浏览器。见[地图显示测试](bench/display.md)。

## 在常驻进程中切换建筑

运行 `& $exe @raw --gpu intel` 后，读取一行包含首图的 JSON，启动场景名是 `initial`。按下列顺序每行发送一个请求并读取一行响应。`load` 新建并激活场景，`switch` 回到常驻场景，两者均绘制新帧。`list` 和 `unload` 只返回场景清单。

```jsonl
{"mode":"load","id":"hall","region":"bench/sample-hall.json"}
{"mode":"switch","id":"initial"}
{"mode":"switch","id":"hall","angle":0.78,"tick":13}
{"mode":"list"}
{"mode":"switch","id":"initial","encode":false}
{"mode":"unload","id":"hall"}
```

- `load` 的 id 需唯一，最多 128 个 UTF-8 字节。可指定 `region`（文件路径或内联 JSON 对象）、`scene`（快照目录）或 `tower:true` 三者之一。读档可指定 `save`、`jar` 及有序的 `packs` 路径数组。未传时继承启动参数，显式传 `packs:[]` 清除叠加。相对路径均基于程序工作目录。例如 `{"mode":"load","id":"wing","region":{"origin":[-480,48,208],"size":[32,64,64]}}`。
- 每个场景保留独立的编辑、光照和网格。所有场景使用启动时的光照策略。每帧沿用原有的独立相机参数语义。加载失败或切换到不存在的 id 时，返回 error 并保留原活动场景。常驻命令可以读取本机路径，只对可信输入开放。
- 默认上限 4 个场景，用 `--resident-limit 1..32` 调整。达到上限时须先主动卸载非活动场景。曾编辑的场景即使已手动撤销，也须明确传 `"discard":true` 才可卸载。程序退出后内存中的编辑随之丢失，不会写回存档。
- `stats.sceneGpuBytes` 为当前场景独占 GPU 缓冲和图集的估算。`stats.source.cache` 报告新选区复用的资源。`--no-resource-cache` 禁用跨选区的资源复用，仍共享设备和已加载的场景。更换资源包栈或检测到文件变化后，新加载使用新数据，已有场景保持原样。

## 数据与资源

- [MCA 读取](core/src/mca.rs) 支持现代 Java 版 sections 和调色板，按需读取主世界 `dimensions/minecraft/overworld/region` 或旧布局 `region`，同时读取可选的 entities 文件。支持内置区块、外置 .mcc、gzip、zlib 和未压缩数据。缺地形列、LZ4 或旧式数值 ID 存档会报错。跨版本不会执行游戏的数据迁移。
- [资源](core/src/pack.rs) 从客户端和项目内置声明出发，按需解压可达依赖。`--pack DIR_OR_ZIP` 可重复传入，后者优先。目录可以是包根或 assets。支持 blockstates、models、纹理、png.mcmeta 和 violet_map/renderers.json。只读 ZIP/JAR，不会把归档内容提取到磁盘。限制包括所有输入归档合计 256 MiB 和 131072 个条目。未实现完整的游戏资源包版本、过滤器及覆盖目录规则。
- [元数据](core/src/resources.rs) 使用 [26.4.1 方块表](data/README.md)、项目覆盖、群系定义与颜色图，按需补默认状态。已用 26.1.2 和 26.4.1 客户端检查模型覆盖，版本、未注册方块见 `stats.source`。模型和实体支持范围仍由项目注册表决定。`--tower --jar` 直接为回归楼加载砖和浅蓝色染色玻璃。`--synthetic` 是独立的两色测试。必须明确选择输入源。输出位置应在存档、快照和输入资源包目录之外。已有 PNG 允许替换，其他文件不会被覆盖。
- **场景快照** 含 scene.json、atlas.png 和 cells.bin。前两者保存模型、注册信息、调色板、群系、机位和 RGBA8 图集。只读取渲染所需的实体字段，不含背包等完整 NBT。cells.bin 每格四字节，小端 u16 状态索引、u8 群系索引、天空光高四位和方块光低四位。顺序为 `x + sizeX * (z + sizeZ * y)`，索引 0 为空气。

## 光照和可见性

- [客户端对照及性能记录](bench/vanilla.md)列出光照、含水与特殊模型的验证方法。光照属性在调色板阶段解析，局部面由顶点位置决定采样权重。16×16 RGB 光照贴图在环境参数变动时更新。

- 默认保留存档光。`missingLight` 以 `[cx,cz,缺天空光,缺方块光]` 声明缺失通道，补算时已有通道固定，邻列可向内传播。默认编辑保留原光照场。
- **需要编辑实时改变光线时加 `--relight`**。在整个选区传播天光、方块光，跨 X、Z 列和 Y 区段。编辑后清除失效光路、重传播并刷新取样受影响的网格。顶面视为露天，选区外部的光源和遮挡不参与重算。可扩大选区让关注区域远离边界。`--column-light` 仅用来复现原 JS 的逐列算法。
- 默认 `--cull frustum` 根据实际顶点包围盒剔除视锥外的区段批次。`--cull none` 关闭该步骤。命令也可用 `"cull":"none"` 或 `"cull":"frustum"` 临时覆盖。`draws` 记录可见批次、几何三角形和计入三次透明提交的三角形数量。`--audit 256` 为离线诊断，比较 3 组各 256 个机位的原始像素，另测原机位逐批试删。详见[实验报告](bench/native.md)。

## 连续预览

省略 `--output` 后首行 JSON 包含 first 和 stats，后续从标准输入逐行读取命令。返回 mode、dirty、times 和 output。dirty 是重建区段数，output 是 PNG data URL。请求错误返回 error 并保留已有编辑。关闭标准输入退出。

```jsonl
{"mode":"view","angle":0.78}
{"mode":"set","changes":[[-51,92,93,0]]}
{"mode":"view","tick":13,"skyDarken":0.08,"ambient":0.08}
{"mode":"view","camera":{"eye":[-22,114,159],"target":[-66,81,75],"fov":43}}
{"mode":"full","toggle":false}
```

每条命令独立指定相机、亮度和动画帧，世界编辑会保留。angle 以弧度计，0.6 对应场景初始视角。可直接给出 eye、target、可选 up 和垂直 fov（默认 45 度），或用 orthoHeight 取代 fov。近裁剪面为 0.1，远裁剪面取 500 与目标距离两倍中的较大值。tick 为非负整数，20 tick 为一秒。skyDarken 和 ambient 均在 0 到 1 之间。skyDarken 默认 1，ambient 缺省时从所选光照配置读取 RGB 环境光，显式指定时使用等值灰度。原生离线相机使用固定光照，实时群系雾和昼夜时间线在 Web 地图中生效。

set 使用绝对坐标 [x,y,z,paletteIndex]。整批验证后应用，重复位置取最后一次。patch、column、brush 在预设目标和场景初值之间切换。full 默认只重建，指定 toggle 为 true 时同时切换 patch。encode 为 false 会执行 GPU 回读，跳过 PNG 和像素传输。

## 职责划分

- [pack](core/src/pack.rs)、[atlas](core/src/atlas.rs)、[model](core/src/model.rs) 和 [instances](core/src/instances.rs) 解析目录与归档叠加、纹理动画、模型继承、变体权重、multipart、旋转、uvlock 与注册模型。
- [scene](core/src/scene.rs)、[light](core/src/light.rs)、[world](core/src/world.rs) 和 [mesher](core/src/mesher.rs) 处理状态与群系染色、跨列光照、邻域采样、AO、面覆盖、含水与流体、贪心合并和可见性。多个脏区段通过 Rayon 并行生成，摄像机变化不重建网格。
- [gpu](gpu/src/gpu.rs) 使用 24 字节顶点、共享索引和常驻区段缓冲。[WGSL](gpu/src/oit.wgsl) 解包位置、选动画帧、平铺采样、裁剪透明像素、合成天空与方块光，再执行 16 桶透明合成。原生版回读全图，浏览器直接提交画布。
