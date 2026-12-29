# 主地图显示层迁移实测

后续两版 WebGPU 的对照见[启动与包体积优化](startup.md)，其中增加了 GPU 队列完成时间和两版独立 Worker 的测试。

对照版本为 `5ddb10b`。旧版通过 Three.js 和 WebGL2 绘制，迁移版通过 Rust、wgpu 和浏览器 WebGPU 绘制。两次测试都使用示例存档主世界同一处建筑、同一客户端资源和 960 × 720 视口。[逐轮样本](display.json)包含输入摘要、适配器、分项计时和像素比较，时间单位为毫秒。存档、客户端、导出的资源和截图只保留在本地。

在这台 Windows 笔记本的 Chrome 159.0.8154.113 无头模式下，Intel UHD Graphics 和 GeForce RTX 3060 Laptop 都更早完成整个选区的绘制。独显显示第一批全精度区块的时间却增加了约 91 ms。两张卡转视角都明显加快，独显单列更新变化很小。

## 从页面导航到地形就绪

用 Playwright 分别打开两版生产构建。每次导航都创建新浏览器进程，启动浏览器的时间在计时区间外。客户端缓存为空，本机 HTTP 服务和系统缓存已预热。每卡先预热一对，再交替顺序测量五对。Chrome 在这台 Windows 机器上明确提示忽略 `powerPreference`。用进程 GPU 参数选择显卡，继而检查 CDP 的渲染设备及 WebGPU 的 `adapter.info`。

本地服务读取从原存档只读抽取的 16 列完整地形和 13 列实体记录。相机从 (-22, 114, 159) 看向 (-66, 81, 75)。计时包括页面、WASM、资源、调度器、请求、解码、构网及显示。下表为从导航开始的中位数。

| 里程碑                                | Intel 旧 | Intel 新 | RTX 旧 | RTX 新 |
| ------------------------------------- | -------: | -------: | -----: | -----: |
| 挂载画布                              |    557.7 |    764.2 |  878.2 | 1285.5 |
| 诊断栏首次报告至少一列 Full           |   1213.6 |   1028.4 | 1457.5 | 1548.7 |
| 诊断栏首次报告 Full 16/16             |   1583.8 |   1241.0 | 1895.4 | 1690.2 |
| Full 16/16 且队列清空后再等两次动画帧 |   1600.8 |   1245.5 | 1906.0 | 1694.1 |

最后一项要求排队、活跃任务、缓存等待、重试、错误均为零，再检查一次仍满足条件。Intel 缩短 22.2%，RTX 缩短 11.1%。五次实测范围分别为 Intel 1532.5～1648.8 → 1162.8～1319.1，RTX 1705.1～2028.6 → 1688.3～1813.9。诊断栏会节流更新，回调也无法证明 GPU 已完成执行。此处以用户看到的页面状态衡量就绪。样本量小，独显两组区间有重叠。

预热样本也保留在 `pages` 的第 0 轮。每张卡的第一轮由新版先访问刚启动的服务，两次分别用时 3363.8、2919.9 ms。服务冷启动成本仅由先访问方承担，故该轮整对排除。未测试远程网络或清空驱动缓存后的启动。

### 生产包体积

两版的 `packages/web/dist/assets` 中所有 JS 与 WASM 文件合计从 1,692,548 增至 1,900,833 字节。用 Node 的 `gzipSync` 默认参数逐文件压缩后，合计从 513,709 增至 610,742 字节（+18.9%）。新显示模块压缩后约 250 kB，原 Three.js 分包约 144 kB。合计包含按需加载的 GLB 模块，排除 CSS、图集与世界数据。远程首次访问还要考虑传输这部分增量的成本。

## 从创建 Worker 到读回像素

受控实验让两版共用当前构建的同一个生产 Worker。区块输入和图集已在内存，计时从创建 Worker 前开始，并行准备 GPU 和网格。读入 16 列全高区块，安装 [64³ 选区](sample-building.json)中 Y 为 48～111 的网格。按地图默认方式放大时用最近邻，缩小时用三线性 mipmap。双方都绘制到画布，经 2D 画布的 `drawImage` 和 `getImageData` 同步读回整幅 RGBA。这里包含读回成本，不包含本地服务、输入预取、图集解码、PNG 编码和 UI。

每卡交替测七对新进程。每次旋转 31 帧，失效并重发 9 列。转视角和更新的中位数及 P95 分别汇总每版 217 帧和 63 次更新。单列更新包含重新解析、构网、替换和读回，输入为原列字节，不能代表跨列方块编辑。

| 工作               | Intel 旧 | Intel 新 | RTX 旧 | RTX 新 |
| ------------------ | -------: | -------: | -----: | -----: |
| 首张图读回         |    961.8 |    617.4 | 1216.2 | 1013.5 |
| 转视角并读回       |     15.0 |      9.8 |    6.1 |    3.7 |
| 转视角并读回 P95   |     18.9 |     12.0 |   9.46 |    5.0 |
| 转视角至提交返回   |      2.6 |      0.6 |    2.2 |    0.4 |
| 单列更新并读回     |     35.8 |     24.8 |   17.8 |   17.5 |
| 单列更新并读回 P95 |    44.89 |    33.04 |  24.58 |  22.61 |

首张图分别缩短 35.8% 和 16.7%，转视角分别缩短 34.7% 和 39.3%。Intel 单列更新缩短 30.7%，RTX 只差 0.3 ms。同步读回对主循环有额外开销，不能直接将这些耗时换算成实际浏览帧率。

### 首帧成本及重复构网

| 分项中位数                   | Intel 旧 | Intel 新 | RTX 旧 | RTX 新 |
| ---------------------------- | -------: | -------: | -----: | -----: |
| 从起点到显示设备与管线就绪   |     67.8 |    517.9 |  457.0 |  907.0 |
| 从起点到 Worker 数据就绪     |    181.5 |    197.9 |  564.0 |  340.5 |
| 其中解析累计                 |     62.5 |     59.9 |   55.6 |   57.9 |
| 全精度网格与传输             |    169.7 |    162.1 |  136.4 |  164.1 |
| 首次安装                     |      4.6 |     20.2 |    3.9 |   20.3 |
| 安装后首次绘制至提交返回     |    540.5 |      2.4 |  455.5 |    2.3 |
| 首次提交后到读回完成         |     47.7 |     79.6 |   33.8 |   84.8 |
| 再生成全精度网格与传输       |    151.3 |    148.4 |  116.6 |  145.2 |
| 步长 2、4、8 的 LOD 构网合计 |     74.9 |     69.9 |   54.1 |   67.8 |

新版在初始化阶段创建管线，安装时整理顶点并上传，旧版在首次绘制时延迟执行部分工作。两行“就绪”互相重叠，提交返回时 GPU 也可能仍在执行，不能把各项相加或将首次提交差异全部视为 GPU 提速。主应用并行启动显示设备和资源加载，但挂载画布更慢。下一步值得单独测量设备请求、管线编译和首批上传。Worker 两侧代码相同，调度、CPU 负载和部分样本期间的后台构建会影响分项，尤其应谨慎解释独显下的重复构网差异。

## 四个视角的画面

固定背景和光照，在水平角 0、1.6、3.1、4.7 弧度分别截图，视场角 43°。每组首对核对全精度和步长 1、2、4、8 网格的 SHA-256，均一致。按 8 位 RGB 三通道计算平均绝对误差（MAE），并统计任意通道绝对误差大于 8 的像素。每幅图有 691,200 像素。

| 设置        | GPU   |  四图 MAE 范围 | 每图超过阈值的像素 |
| ----------- | ----- | -------------: | -----------------: |
| 地图采样    | Intel |   0.570～1.132 |     16,729～25,964 |
| 地图采样    | RTX   |   0.583～1.201 |     17,171～26,354 |
| 关闭 mipmap | Intel | 0.0247～0.0314 |           776～805 |
| 关闭 mipmap | RTX   | 0.0055～0.0127 |           108～176 |

默认采样下，2.42%～3.81% 的像素超过阈值。额外各测三对最近邻采样后，上限降至 0.117%。这说明差异主要与纹理过滤有关。新版在平铺坐标取小数之前计算导数，避免平铺接缝导致错误的 mip 层级。截图仍有少量栅格边缘差异。完整 UI 截图保留时间变化和动画，仅用于目视核对。这里的像素统计不覆盖所有天空、媒体和 GLB 材质组合。

## 复现

在仓库根目录使用 PowerShell 7。先完成[构建环境配置](../../docs/development.md)。将 `VIOLET_MCA_TEST_SAVE`、`VIOLET_TEST_CLIENT_JAR` 和 `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` 指向本地存档、匹配的客户端和 Chrome。历史版本在单独的工作树构建。补丁仅给旧版测试入口加上相同的采样、读回和分段计时，不改旧版生产应用。

```powershell
$old = '../violet-display-baseline'
git worktree add --detach $old 5ddb10b
pnpm --dir $old install --frozen-lockfile
pnpm --dir $old --filter '@violet-map/web...' build
git -C $old apply --unidiff-zero (Resolve-Path renderer/bench/display-baseline.patch).Path
pnpm --filter '@violet-map/web...' build
foreach ($gpu in 'low','high') {
  pnpm exec tsx --conditions=development scripts/bench/display-page.ts --baseline "$old/packages/web/dist" --gpu $gpu --runs 5 --warmups 1
}

New-Item -ItemType Directory -Force renderer/results | Out-Null
$region = Get-Content renderer/bench/sample-building.json -Raw | ConvertFrom-Json
$region.origin[1] = -64
$region.size[1] = 384
$region | ConvertTo-Json -Depth 8 | Set-Content renderer/results/full.json -Encoding utf8NoBOM
Push-Location renderer
cargo build --release --locked --bins
& target/release/violet-renderer.exe --save $env:VIOLET_MCA_TEST_SAVE --jar $env:VIOLET_TEST_CLIENT_JAR --region results/full.json --prepare results/full
Pop-Location

$common = @('--dimension', "$env:VIOLET_MCA_TEST_SAVE/dimensions/minecraft/overworld", '--fixture', 'renderer/results/full', '--region', 'renderer/bench/sample-building.json', '--baseline', $old, '--cold', '--turns', '31')
foreach ($vendor in 'intel','nvidia') {
  $card = @('--vendor', $vendor)
  if ($vendor -eq 'nvidia') { $card += '--high' }
  node scripts/bench/renderer.mjs @common @card --mipmaps --runs 7 --out "renderer/results/display-paired-$vendor"
  node scripts/bench/renderer.mjs @common @card --runs 3 --out "renderer/results/display-nearest-$vendor"
}
node scripts/bench/webgpu-probe.mjs
```

输出目录 `renderer/results/full` 应为空或尚不存在。脚本会从当前构建选取 Worker，运行对照时检查适配器和网格摘要。兼容性探针会分别请求两种功耗偏好并强制测试原子深度路径，实际创建地图管线、等待队列并读取像素。本机两张卡的常规路径和 Intel 强制原子路径均成功。其它浏览器、移动 GPU 和真正缺少可选特性的硬件尚待验证，详见[能力要求与资源上限](../../docs/transparency.md)。
