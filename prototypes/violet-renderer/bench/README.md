# 预览性能与图像对照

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

## 测量口径

合成建筑含 41,079 个方块，覆盖 48 个 16³ 区段，画面 960 × 720。只有不透明立方体和玻璃，天空光固定 15，方块光固定 0。JS 的 [scene.js](scene.js) 直接调用 Violet Map 的建模、区段网格、地形材质及透明渲染代码。该测试没有加载真实资源包、世界文件或地图服务，也不包含动态光传播。

每个实现独立启动 7 个进程。冷启动 wall 从 Node 调用 Playwright 启动浏览器或创建原生子进程开始，至 Node 收到含完整 PNG 的首条结果。计时覆盖宿主启动、初始化、首次绘制、回读、编码和 base64 传输，排除父进程启动、Vite 内存打包、回环 HTTP 服务启动、Rust 编译、图像核对及文件写入。操作系统和驱动缓存会跨进程保留。先核对实际 GPU 和图形后端，换显卡所得差异不能单独归因于实现语言。

在最后一个进程里，先执行单块和开窗的可逆性测试，随后按轮次轮换下列六项的起始顺序。每项先预热 6 次，再测 30 次。两端使用相同的角度序列。每轮的 PNG 命令共用角度，raw 额外偏移 1.25 弧度的正弦相位，保证换相机命令的视角发生变化。不能用 view 减 raw 精确推算编码时间。JS 使用预先指定的区段集合，原生端根据改动范围计算并检查数量。

| 操作   | 工作量                                       |
| ------ | -------------------------------------------- |
| view   | 只换相机，返回 PNG                           |
| patch  | 切换 (42, 28, 60) 的方块，重建一个区段       |
| column | 切换同一方块，重建整列三个区段               |
| brush  | 切换 8 × 4 窗洞，跨 X、Y 边界重建四个区段    |
| full   | 切换同一方块，重建全部 48 个区段             |
| raw    | 只换相机并回读 RGBA，跳过 PNG 编码与像素传输 |

results.json 保存每次的毫秒数及最近秩分位数，summary 数组顺序为 P50、P95。冷启动只有 7 次，建议报告中位数及范围。热测 wall 从 Node 发起单次调用到收到完整结果。mesh 包含编辑与相机设置，install 记录几何替换，submit 记录提交，readEncode 包括回读及编码。各阶段可能等待 GPU，无法单独代表 GPU 用时。各列分位数也不能直接相加。

## 图像检查

每次保留 first、view、patch、brush 四张 PNG。初始相机角度为 0.6 弧度，转角图为 0.78 弧度。按 RGBA 像素核对编辑产生可见变化、编辑后的增量图与完整重建一致、反向操作恢复首图，以及转回初始角度恢复首图。自检未通过时会保留误差统计并返回非零退出码。

compare 只读两个已有结果目录，另存 comparison.json。两端分别称为 left 和 right，speedup 为前者的 wall 中位数除以后者。errors 中 changed 统计至少一个通道不同的像素数，over1 和 over8 统计最大通道差大于 1 和 8 的像素数。max、mae 和 rmse 为全部 RGBA 通道的最大绝对误差、平均绝对误差和均方根误差，取值范围 0 至 255。edits 单独比较每一端相对其首图的编辑像素集合，iou 为交并比。跨后端的误差仅报告，不设通过阈值。
