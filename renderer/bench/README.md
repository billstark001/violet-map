# 预览性能与图像对照

## 常驻切换与 Vulkan 分段计时

见[常驻实测与复现命令](resident.md)。包含系统驱动发现对照、关闭资源缓存对照、覆盖已有编辑和错误恢复的 GPU 集成测试。以下首图驱动使用程序当前的默认驱动发现策略。

## 从原始存档到首图

测量结果和环境见[原生读档报告](native.md)。从 `prototypes/violet-renderer` 目录运行。以下测量由 Rust 驱动，`$saveDirectory` 和 `$clientJar` 指向本地存档和匹配的 26.1.2 客户端。快照目录须不存在或为空。省略 `--scene` 可只测两种原始读档模式。

```powershell
cargo build --release --locked --bins --examples
$exe = '.\target\release\violet-renderer.exe'
$raw = @('--save', $saveDirectory, '--jar', $clientJar, '--region', 'bench/surv.json')
& $exe @raw --prepare results/native-real
foreach ($gpu in 'intel','nvidia') {
  & .\target\release\examples\cold.exe --exe $exe @raw --scene results/native-real --gpu $gpu --runs 7 --out "results/cold-$gpu.json"
  if ($LASTEXITCODE) { throw 'cold test failed' }
  & $exe @raw --gpu $gpu --audit 256 > "results/audit-$gpu.json"
  if ($LASTEXITCODE) { throw 'visibility audit failed' }
}
```

`cold` 为每个样本创建独立进程，轮换 raw、relight、snapshot 三组的起始顺序，校验适配器和各组 PNG。`--audit` 是同一设备上的成对重绘。两项均保留系统和驱动缓存。浏览器兼容性可单独运行 `node bench/webgpu-probe.mjs` 检测，生成 results/webgpu-probe.json，只创建管线。浏览器探针依赖工作区 Playwright 和 Chrome。

## 复现旧版 JS 与 Rust 对照

从仓库根目录运行。沿用工作区的 Vite、Playwright 和 sharp，原生端使用已编译的 release 程序。Windows 默认启动安装在 Program Files 的 Chrome，也可通过环境变量 PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH 指定可执行文件。其他系统默认使用 Playwright Chromium。

```powershell
$bench = 'prototypes/violet-renderer/bench/run.mjs'
$results = 'prototypes/violet-renderer/results'
$exe = 'prototypes/violet-renderer/target/release/violet-renderer.exe'

# 自检各启动一次，测试全部命令，跳过性能采样
node $bench js --smoke
node $bench native --exe $exe --gpu intel --smoke
node $bench compare "$results/js-smoke" "$results/native-intel-smoke"

# 正式测试请顺序运行
node $bench js --gpu intel
node $bench native --exe $exe --gpu intel --backend vulkan
node $bench compare "$results/js" "$results/native-intel-vulkan"

# 另测独显，Chrome 启用高性能 GPU 启动参数并核对实际设备名称
node $bench js --gpu nvidia
node $bench native --exe $exe --gpu nvidia --backend vulkan
node $bench compare "$results/js-nvidia" "$results/native-nvidia-vulkan"

# 额外测试 D3D12
node $bench native --exe $exe --gpu intel --backend dx12
node $bench compare "$results/js" "$results/native-intel-dx12"
node $bench native --exe $exe --gpu nvidia --backend dx12
node $bench compare "$results/js-nvidia" "$results/native-nvidia-dx12"

# 固定相机重绘 60 次，另测自定义编辑和重复写入
node prototypes/violet-renderer/bench/repeat.mjs $exe intel vulkan
```

每个命令可用 --out DIR 指定本次输出目录。默认目录按运行类型、指定的 GPU 和后端区分，同一配置再次运行会覆盖同名结果。原生参数也可用 VIOLET_RENDERER_EXE、VIOLET_GPU、VIOLET_BACKEND 传入，命令行优先。省略后端时由程序选择，默认目录名也不含后端。--timeout-ms 控制单次启动及单条请求的等待上限，默认 60000 毫秒。

## 存档和原版材质

先在仓库根目录准备测试输入。`$clientJar` 为 26.1.2 的客户端 JAR，`$saveDirectory` 为 Surv#Vanilla 根目录。省略 --save 可只准备 tower。脚本在 results/fixtures 下缓存提取的 assets，读取原始 MCA 时不启动游戏或地图服务。

```powershell
node --conditions=development --import tsx prototypes/violet-renderer/bench/prepare.ts --jar $clientJar --save $saveDirectory
$scene = "$results/fixtures/real"
$gpu = 'intel'
$base = "$results/run-real-$gpu"
node $bench js --gpu $gpu --scene $scene --out "$base-js"
node $bench native --exe $exe --gpu $gpu --backend vulkan --scene $scene --out "$base-native"
node $bench compare "$base-js" "$base-native" --out $base
node prototypes/violet-renderer/bench/check-assets.mjs $exe $gpu
```

独显组用 nvidia。重算组在 js 和 native 两行均加 `--relight`，并改用新的输出目录。为与旧版 JS 的逐列重算一致，Node 驱动会把该参数映射为 Rust 的 `--column-light`。直接调用 Rust 的 `--relight` 会跨列传播。合成楼组使用 results/fixtures/tower。check-assets 对比预先构建的图集与 Rust 直接叠加同版本完整资源目录的首图，检查纯着色器操作无需重建区段。依赖真实样本和客户端提取缓存。

compare 核对场景文件摘要、光照模式、区段数、三角形数、可见性汇总、实体模型数和各操作重建数量。比较结果包含 comparison.json 和独立的 compare.html。后者包含两端原图，可拖动滑杆、切换四帧或逐像素查看色差，文件应与存档图像一样只保留在本地。

## JS 对照的测量口径

不传 --scene 时两端显式使用原始纯色对照。合成建筑含 41,079 个方块，覆盖 48 个 16³ 区段，画面 960 × 720。只有不透明立方体和玻璃，天空光固定 15，方块光固定 0。JS 的 [scene.js](scene.js) 直接调用 Violet Map 的建模、区段网格、地形材质及透明渲染代码。加上 --scene 后，两端分别读取同一份 scene.json、cells.bin 和 atlas.png。JS 通过本机回环接口取这三个文件，Rust 从文件系统读取。两端从原始模型定义生成各自网格。JAR 解包、存档裁剪和公共图集准备都在计时外。

每个实现独立启动 7 个进程。冷启动 wall 从 Node 调用 Playwright 启动浏览器或创建原生子进程开始，至 Node 收到含完整 PNG 的首条结果。计时覆盖宿主启动、初始化、首次绘制、回读、编码和 base64 传输，排除父进程启动、Vite 内存打包、回环 HTTP 服务启动、Rust 编译、图像核对及文件写入。操作系统和驱动缓存会跨进程保留。先核对实际 GPU 和图形后端，换显卡所得差异不能单独归因于实现语言。

在最后一个进程里，先执行单块和开窗的可逆性测试，随后按轮次轮换下列六项的起始顺序。每项先预热 6 次，再测 30 次。两端使用相同的角度序列。每轮的 PNG 命令共用角度，raw 额外偏移 1.25 弧度的正弦相位，保证换相机命令的视角发生变化。不能用 view 减 raw 精确推算编码时间。真实场景下两端按每个编辑位置与光照变化的邻域计算脏区段。下表给出合成场景的工作量，真实坐标和统计见[实测报告](real-world.md)。

| 操作   | 工作量                                       |
| ------ | -------------------------------------------- |
| view   | 只换相机，返回 PNG                           |
| patch  | 切换 (42, 28, 60) 的方块，重建一个区段       |
| column | 切换同一方块，重建整列三个区段               |
| brush  | 切换 8 × 4 窗洞，跨 X、Y 边界重建四个区段    |
| full   | 切换同一方块，重建全部 48 个区段             |
| raw    | 只换相机并回读 RGBA，跳过 PNG 编码与像素传输 |

results.json 保存每次的毫秒数及最近秩分位数，summary 数组顺序为 P50、P95。冷启动只有 7 次，建议报告中位数及范围。热测 wall 从 Node 发起单次调用到收到完整结果。mesh 包含编辑与相机设置，install 记录几何替换，submit 记录提交，readEncode 包括回读及编码。各阶段可能等待 GPU，无法单独代表 GPU 用时。各列分位数也不能直接相加。

可在原型目录中用上述 JS 参考快照验证 Rust 读取的逐格数据、图集像素和模型定义。

```powershell
$env:VIOLET_MCA_TEST_SAVE = $saveDirectory
$env:VIOLET_TEST_CLIENT_JAR = $clientJar
cargo test --release --locked --all-targets -- --include-ignored
```

## 图像检查

每次保留 first、view、patch、brush 四张 PNG。初始相机角度为 0.6 弧度，转角图为 0.78 弧度。按 RGBA 像素核对编辑产生可见变化、编辑后的增量图与完整重建一致、反向操作恢复首图，以及转回初始角度恢复首图。自检未通过时会保留误差统计并返回非零退出码。

compare 只读两个已有结果目录，另存 comparison.json。两端分别称为 left 和 right，speedup 为前者的 wall 中位数除以后者。errors 中 changed 统计至少一个通道不同的像素数，over1 和 over8 统计最大通道差大于 1 和 8 的像素数。max、mae 和 rmse 为全部 RGBA 通道的最大绝对误差、平均绝对误差和均方根误差，取值范围 0 至 255。edits 单独比较每一端相对其首图的编辑像素集合，iou 为交并比。跨后端的误差仅报告，不设通过阈值。
