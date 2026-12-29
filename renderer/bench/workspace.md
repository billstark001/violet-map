# 工作区拆分与浏览器实测

本页记录历史版本。复现文末的 Worker 对比命令请检出 `5ddb10b`。当前地图的 WebGPU 与旧版显示层对照见[显示层迁移实测](display.md)。

对照基线为 `4e215e4`。同一台 Windows 笔记本，Intel UHD Graphics 与 GeForce RTX 3060 Laptop，建筑取自示例存档的主世界，图像均为 960 × 720。保存原始计时与哈希，不随仓库分发存档、资源包、生成网格或截图。

## 地图生产 Worker

在 Chrome 159.0.8154.113 无头模式使用 ANGLE D3D11。每轮交替先测 JS 或 WASM。两边都从 Vite 的生产构建取出 Worker，用同一套地图 ChunkScene、材质和透明合成管线。测试每次建立一个 Worker，发送 16 个完整区块列及可用的实体数据。测量从创建 Worker 到 WebGL 像素回读，包括 Worker 代码加载、WASM 实例化、资源初始化、WebGL 上下文、解析、网格传输、安装和着色器首次绘制。浏览器进程已启动，输入已从磁盘读入，图集已解码。不含地图服务、网络下载、调度器、IndexedDB 和 PNG 编码。因 GPU 初始化与区块准备并行，各项中位数不能相加。

[逐轮观测和四视角差异](workspace-browser.json)。下表是毫秒中位数，Intel 与 RTX 分别为 7 和 5 对全新浏览器进程。

| 工作                           | Intel JS | Intel WASM | RTX JS | RTX WASM |
| ------------------------------ | -------: | ---------: | -----: | -------: |
| 首张图                         |   1906.6 |      888.5 | 1986.4 |   1111.6 |
| 16 列解析，Worker 内累计       |    101.3 |       61.4 |  102.2 |     48.4 |
| 首次全精度网格与传输           |   1127.4 |      154.9 | 1031.9 |    137.7 |
| 首次安装、绘制与读回           |    532.6 |      544.6 |  383.3 |    401.6 |
| 全部重新生成并传输             |    811.9 |      135.8 |  656.8 |    126.5 |
| 步长 2、4、8 的 LOD 总计       |    520.2 |       63.3 |  463.0 |     56.5 |
| 单列重发、重新生成、替换和回读 |     80.7 |       34.9 |   58.3 |     16.1 |
| 仅转视角并回读                 |     13.9 |       14.9 |    4.1 |      4.4 |

单列更新每轮 9 次，重发已有的 MCA 字节，模拟单列失效，不包含跨列编辑或网络开销。相机每轮旋转 9 帧或 31 帧。另在同一个 Intel 浏览器内重开页面，7 轮每轮 61 帧，427 帧中位数 JS 11.8 ms、WASM 10.8 ms。该组首图为 1208.1 和 416.6 ms。两边使用同一个 WebGL 绘制器，转视角不调用网格生成。现有结果没有显示稳定的相机加速。WASM 的主要收益来自 CPU 网格与 LOD。静态包也有成本，Worker 从约 417 kB JS 变为约 10 kB JS 和 695 kB WASM，WASM gzip 后约 240 kB。

### 画面和输入核对

图集和模型必须覆盖整列。最初误用仅覆盖选区高度的材质快照，地下未注册的方块在 Rust 会用占位模型，旧 JS 会漏绘。改用全高度快照后，16 列共 383 个区段、16,522,672 字节网格。绘制时仅安装选区内的区段。两边对区段可见性、分层网格和四档 LOD 按键排序后比较全部有效字节，校验和一致。四个机位中每张最多 1 个 RGB 像素不同，Intel 的最大平均绝对通道误差约 0.000163（0–255）。网格逐字节相同不保证 GPU 逐像素相同。

## 原生 Vulkan

[交替运行的全部 1,200 个计时](workspace-native.csv)。使用同一版 switch 驱动，每轮各启动一次旧、新 CLI，按轮交换先后。每组每卡每版 10 次启动，加载 B 后返回 A、B 各四次。计时到父进程收到包含 PNG 的完整回复并解析完 JSON。每组还在独立进程校验 B 的画面和所有常驻切换的零脏区段。下表为最终发布配置在未并行运行其它构建时的中位数，单位 ms。

| 任务               | Intel 原版 | Intel 新版 | RTX 原版 | RTX 新版 |
| ------------------ | ---------: | ---------: | -------: | -------: |
| 原始存档到首张 PNG |     277.83 |     254.31 |   466.79 |   446.98 |
| 首次加载 B         |      33.93 |      34.08 |    28.11 |    27.29 |
| 切回 A             |      12.19 |      11.90 |     7.50 |     7.57 |
| 再访 B             |       9.82 |       9.50 |     6.84 |     6.75 |

CSV 中 `paired` 是拆分后保留符号的首次交替测试。Intel 首图从 281.37 增至 307.95 ms，RTX 从 455.50 增至 477.84 ms，差异主要出现在 Vulkan 实例创建和进程外墙钟时间，帧内耗时变化较小。发布版只去掉 CLI 符号，Windows 可执行文件约 15.2 MB 降至 10.4 MB。`strip` 组与发布验收并行，首图为 Intel 361.24 / 349.67 ms、RTX 603.62 / 603.83 ms。`quiet` 是上表最终组。冷启动易受驱动、系统缓存与后台负载影响，不能把全部差值归因于符号表。常驻路径没有出现一致的回退。

## 复现

在地图根目录执行。先完成根目录 README 的工具链设置。`$save` 指向存档根目录，`$jar` 指向与存档匹配的客户端。旧 Worker 可通过单独检出基线获得，省略 `--baseline` 可只跑新实现。

```powershell
pnpm build
git worktree add --detach ../violet-js-benchmark 4e215e4
pnpm --dir ../violet-js-benchmark install --frozen-lockfile
pnpm --dir ../violet-js-benchmark --filter '@violet-map/web...' build
$baseline = (Get-ChildItem ../violet-js-benchmark/packages/web/dist/assets/meshWorker-*.js).FullName
New-Item -ItemType Directory -Force renderer/results | Out-Null
$region = Get-Content renderer/bench/sample-building.json -Raw | ConvertFrom-Json
$region.origin[1] = -64
$region.size[1] = 384
$region | ConvertTo-Json -Depth 8 | Set-Content renderer/results/full.json -Encoding utf8NoBOM
Push-Location renderer
cargo build --release --locked --bins --examples
$exe = 'target/release/violet-renderer.exe'
& $exe --save $save --jar $jar --region results/full.json --prepare results/full
Pop-Location
$argsWeb = @('--dimension', "$save/dimensions/minecraft/overworld", '--fixture', 'renderer/results/full', '--region', 'renderer/bench/sample-building.json', '--baseline', $baseline)
node scripts/bench/renderer.mjs @argsWeb --cold --runs 7 --out renderer/results/cold-browser
node scripts/bench/renderer.mjs @argsWeb --turns 61 --runs 7 --out renderer/results/rotations
node scripts/bench/renderer.mjs @argsWeb --cold --high --turns 31 --runs 5 --out renderer/results/high
```

使用系统 Chrome 时，可设置 `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH`。高性能 GPU 启动参数不保证切换成功，核对输出里的实际型号。原生部分参见[常驻驱动命令](resident.md)，使用 `--runs 1` 交替指定两版 `--exe`，两边共用相同输入、机位和驱动。独立 WebGPU 查看器另有真实画布、PNG、编辑与撤销验收，不纳入上述 WebGL Worker 时间。
