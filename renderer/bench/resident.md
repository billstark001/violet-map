# Vulkan 初始化与常驻建筑切换

**首次从存档出图**在这台双显卡笔记本上需要 Intel 290 ms、RTX 472 ms。保留进程，**加载另一个选区**分别约 36 ms 和 30 ms。**切回已加载的建筑**约 12 ms 和 8 ms，包括重新绘制、回读和传输完整 PNG。

[命令协议](../README.md#在常驻进程中切换建筑) · [420 次计时](switch.csv) · [45 次 Vulkan 探针数据](vk-stages.csv) · [上次首图基线](native.md)

## 320 ms 花在哪里

原来的 `stats.init.instanceMs` 包住整个 `wgpu::Instance::new`，包括 Vulkan 加载器准备、扩展和图层发现、实例创建等。此时还没有用 wgpu 的适配器列表选择显卡。Windows 本机的加载器调试日志同时出现了 Intel、NVIDIA 两套驱动清单，且启用了 NVIDIA Optimus、Present 以及 OBS 图层。

[原生 Vulkan 探针](../cli/examples/vk-startup.rs) 使用 ash，按照 wgpu-hal 31.0.1 在 Windows release 下所用的四个可用实例扩展构造实例。分别测量获取扩展数量和填充数组。第二组在已知本机支持这些扩展的条件下，将实例创建提前。每种配置 5 个新进程，轮换起始顺序。表中为中位数，单位 ms。

| 项目                   |   常规顺序 | 先创建后查询 |
| ---------------------- | ---------: | -----------: |
| 打开 Vulkan 加载器     |       3.72 |         3.71 |
| 查询实例版本           |      12.15 |        10.93 |
| 查询扩展数量           |     210.34 |         6.35 |
| 获取扩展列表           |       4.71 |         4.19 |
| 枚举图层               |       8.20 |         7.33 |
| vkCreateInstance       |      80.27 |       282.03 |
| 合计，物理设备枚举之前 | **316.69** |   **314.65** |

交换顺序后，约 200 ms 的成本跟着首次需要驱动参与的调用移动。再限制发现范围，考察不同驱动及图层组合。所有实验都保留系统和驱动缓存。

| 发现范围                           | 扩展数量查询 | vkCreateInstance |       总计 |
| ---------------------------------- | -----------: | ---------------: | ---------: |
| 系统默认                           |       210.34 |            80.27 |     316.69 |
| 两套驱动，关闭隐式层               |       217.20 |            78.78 |     324.61 |
| 仅选 NVIDIA 驱动                   |       202.61 |            61.45 |     292.59 |
| 仅选 Intel 驱动                    |        57.12 |           116.38 |     202.49 |
| 仅选 Intel，另排除两层 NVIDIA 图层 |        53.71 |            32.80 | **113.89** |

**判断**。主要耗时可以定位到首次驱动发现和初始化，尤其是 NVIDIA 驱动参与时。只限制 Intel 驱动仍会让 NVIDIA 的两个隐式层加载同一个驱动库，所以分别测了两项干预。未进一步拆分驱动内部的文件访问、设备唤醒等成本。调换枚举顺序或关闭所有隐式层都没有显示收益。生产代码保留 wgpu 的标准实例创建和能力协商，ash 仅供测试。

**实际改动**。[CLI 初始化逻辑](../cli/src/discovery.rs) 只在 Windows x64、Vulkan、显式 `--gpu intel` 或 `--gpu nvidia`、无已有 `VK_*` 环境设置时尝试按驱动清单文件名筛选。Intel 选择 igvk64.json，同时排除 VK_LAYER_NV_optimus、VK_LAYER_NV_present。NVIDIA 选择 nv-vk64.json，保留图层。未禁用其他捕获工具。过滤仅作用于命令行进程，在上下文打开后恢复。打开失败时恢复系统发现并重试同一选卡条件。`--system-vulkan` 可显式关闭，默认的 `--gpu auto` 也保留系统策略。

筛选依赖加载器版本和清单命名。Khronos 的驱动筛选要求加载器构建时使用 1.3.234 或更新的 Vulkan 头文件，旧加载器可能忽略设置。`stats.discovery` 为 system、vendor 或 fallback，vendor 表示应用请求了筛选，并不证明加载器采纳。`contextMs` 包含可能的重试，`init.instanceMs` 仅统计成功打开的那次。可参看 [Khronos 驱动筛选](https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderDriverInterface.md#driver-filtering) 和 [图层筛选](https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderLayerInterface.md#layer-filtering)。

## 从 A 到 B 再切回

环境为 Windows、i7-11800H、Intel UHD 101.7088、RTX 3060 Laptop 610.60、Vulkan Loader 1.4.341、Rust release、wgpu 31.0.1。示例存档的主世界与本地 26.1.2 客户端，保留存档光，输出 960×720 RGBA PNG。两选区均为 64³，完全不重叠。

| 场景                                     | 起点          | 非空气格 | 状态 |  三角形 | 独占 GPU 分配估算 |
| ---------------------------------------- | ------------- | -------: | ---: | ------: | ----------------: |
| [A 原建筑](sample-building.json)         | (-96,48,48)   |   64,455 |  313 | 175,618 |         15.66 MiB |
| [B 尖顶石砖大厅和木楼](sample-hall.json) | (-480,48,208) |   70,292 |  223 |  97,136 |         10.27 MiB |

每种配置每卡 7 个新进程，每进程首次读入 A，然后首次载入 B，再往返 4 对。首次从 spawn 前开始，后续从发送命令前开始，终点都为父进程收全 PNG data URL 并解析 JSON。排除编译、结果验证、退出和落盘。没有清空文件和驱动缓存。各模式分组运行，单个样本和小幅差距容易受负载影响。表中为端到端中位数，单位 ms。

| 工作                              |  Intel UHD | RTX 3060 Laptop |
| --------------------------------- | ---------: | --------------: |
| 系统发现，实例创建                |     336.67 |          325.60 |
| 指定厂商，实例创建                | **129.60** |      **305.88** |
| 系统发现，首次 A                  |     497.53 |          489.86 |
| 指定厂商，首次 A                  | **289.87** |      **471.56** |
| 首次加载 B，只复用 GPU 设备与管线 |      76.03 |           69.43 |
| 首次加载 B，再复用资源缓存        |  **36.34** |       **30.06** |
| 每个进程第一次从 B 切回 A，7 次   |      13.38 |            8.87 |
| 所有切回 A，28 次                 |  **12.45** |        **8.28** |
| 所有再次切到 B，28 次             |      10.35 |            7.98 |

指定厂商组首次 A 范围为 Intel 267.71–1736.05 ms、RTX 442.64–487.52 ms。Intel 第一轮离群值未剔除，其进程内初始化为 181.97 ms，额外延迟出现在内部计时段外，原因未确认。首次 B 范围为 Intel 33.98–44.23 ms、RTX 27.52–32.38 ms。切回 A 的 P95 为 16.84 和 10.71 ms。多个阶段并行或包含，不能直接相加。

### 缓存复用了什么

- 常驻进程共享设备、队列、五条渲染管线、帧目标、读回和索引缓冲。每个场景独立持有编辑状态、光照、图集绑定和区段网格。表中显存估算含预留的顶点缓冲、图集、动画表、区段原点，不含驱动、共享分配、临时上传或 CPU 内存。
- 从 A 加载 B 时命中客户端包索引，方块状态定义 59/94、解析模型 143/232、解码纹理 83/118、已烘焙模型 92/235。烘焙面按纹理名重新绑定 B 的图集编号。B 的 CPU 加载中位数从 Intel 55.88、RTX 55.64 ms 降到 15.54、15.26 ms，包含约 5.6 ms 的 MCA 读取。
- 资源缓存保留最近一套有序资源包，以路径、文件大小和修改时间验证。目录包还需遍历清单。相同大小且保留时间戳的替换可能无法识别，必要时可重启或用 `--no-resource-cache`。方块定义和模型各按 JSON 原文计 8 MiB、图块约 32 MiB、烘焙模型约 16 MiB，每类最多 8192 项，达到预算时按类重置。这些是缓存负载的预算，进程内存另含归档和运行时对象。快照可自带不同名实映射，独立解析。
- 336 次常驻切换均为零区段重建，仍实际绘制、回读和编码。每一组都用独立进程读取 B 核对，A 与启动首图核对。Intel 的 B 存在两个 PNG 变体，实测差异在像素 (256,313)，仅 1 个色阶。旧程序固定 B 重绘 45 帧也有 18 帧与首帧不同。驱动只接受最大差异 ≤1 且所有变体均能在独立进程不切场景时逐字节复现的情况，超过 64 次重绘仍未复现则失败。A 和 RTX 的 B 均只有一个变体。独立回归还验证了编辑保留、撤销、错误恢复和卸载保护。
- [逐次 CSV](switch.csv) 中 vendor 是默认厂商优化，system 是同版本使用系统发现，fresh 是禁用资源复用、仍启用厂商优化。variant 是同组同场景的 PNG 变体编号。pair 取 1 至 4 表示常驻切换轮次。load、bind 和 frame 分别为 CPU 加载、GPU 资源绑定、网格到编码时间，均以 ms 计。

## 复现

在原型目录使用 PowerShell 7。`$saveDirectory` 和 `$clientJar` 指向匹配的只读输入。使用自己的存档时需要替换两份区域配置。`--relight` 可额外测跨区块重算。

```powershell
cargo build --release --locked --bins --examples
$exe = '.\target\release\violet-renderer.exe'
$driver = '.\target\release\examples\switch.exe'
$raw = @('--save', $saveDirectory, '--jar', $clientJar, '--region', 'bench/sample-building.json', '--other', 'bench/sample-hall.json')
foreach ($gpu in 'intel','nvidia') {
  & $driver --exe $exe @raw --gpu $gpu --runs 7 --out "results/switch-vendor-$gpu.json"
  & $driver --exe $exe @raw --gpu $gpu --runs 7 --system-vulkan --out "results/switch-system-$gpu.json"
  & $driver --exe $exe @raw --gpu $gpu --runs 7 --fresh --out "results/switch-fresh-$gpu.json"
}

$env:VIOLET_MCA_TEST_SAVE = $saveDirectory
$env:VIOLET_TEST_CLIENT_JAR = $clientJar
$env:VIOLET_TEST_GPU = 'intel'
cargo test --release --locked --test session -- --ignored
```

Windows 探针仅用于支持这些扩展的机器。`all` 和 `after` 分别是常规和交换顺序，探针不会自动设置加载器筛选变量。例子只给测试子进程设置变量。

```powershell
$probe = (Resolve-Path '.\target\release\examples\vk-startup.exe').Path
& $probe all
& $probe after
$p = [Diagnostics.ProcessStartInfo]::new($probe)
$p.UseShellExecute = $false
$p.Environment['VK_LOADER_DRIVERS_SELECT'] = 'igvk64.json'
$p.Environment['VK_LOADER_LAYERS_DISABLE'] = 'VK_LAYER_NV_optimus,VK_LAYER_NV_present'
$child = [Diagnostics.Process]::Start($p)
$child.WaitForExit()
```

[分段数据](vk-stages.csv) 中 intel、nvidia 仅按相应清单过滤，intel-isolated 另排除 `VK_LAYER_NV_*`，nolayers 仅关闭隐式层。only-intel-driver 和 only-nv 直接用本机驱动清单作为 `VK_DRIVER_FILES`，only-ig 再排除 NVIDIA 图层。这些仅用于归因，运行时代码未使用具体驱动目录。
