# Violet Renderer

独立的 Rust + wgpu 离屏建筑预览原型。可执行文件直接枚举显卡，生成区段网格，渲染到 GPU 纹理，读回并编码为 PNG。单次出图和常驻会话都无需 Node、浏览器、窗口或地图服务。只有与原版 JS 对照的脚本需要仓库的前端依赖。

本原型针对同一栋建筑验证从编辑到出图的完整路径。世界大小为 64 × 48 × 64（X/Y/Z），初始包含 41,079 个方块。支持空气、不透明砖和玻璃，天空光固定为 15，方块光固定为 0。动态光传播、通用资源包、MCA 存取和其他方块模型仍由后续工作处理。

- [world.rs](src/world.rs) 在进程内创建场景。按 16³ 区段计算面剔除、环境光遮蔽、贪心合并及可见性掩码。逐批校验所有改动，按最后写入去重，对实际变化的方块额外采样一格邻域。
- [gpu.rs](src/gpu.rs) 复用设备、各区段的顶点和索引缓冲、渲染目标及回读缓冲。换视角无需重新生成网格，编辑后只更新受影响的区段。仍然绘制和回读完整的画面。
- [pipeline.rs](src/pipeline.rs) 和 [oit.wgsl](src/oit.wgsl) 按照 [Violet Map 的透明渲染设计](../../docs/transparency.md) 执行不透明、深度范围、16 桶光学厚度、颜色累积和合成五步。依赖 RGBA32F 混合能力。缺少能力时报告错误，避免静默切换渲染策略。

## 构建和单次出图

在本目录执行。已在 Windows 上验证 rustup 的 stable-x86_64-pc-windows-gnu 工具链、MinGW-w64、Vulkan 和 D3D12。Cargo.lock 锁定依赖。非 Windows 平台未验证。

```powershell
cargo build --release --locked
cargo test --release --locked
$exe = '.\target\release\violet-renderer.exe'
& $exe --gpu intel --output building.png
& $exe --gpu nvidia --backend vulkan --angle 0.78 --output rotated.png
& $exe --gpu intel --camera '{"eye":[32,120,32],"target":[32,22,32],"orthoHeight":80}' --output top.png
```

在仅有 MinGW 链接器的 Windows 主机上，可用 `rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal --component rustfmt,clippy` 安装，再在本目录执行 `rustup override set stable-x86_64-pc-windows-gnu`。上面的 JSON 参数示例使用 PowerShell 7。

默认在 Windows 选择 Vulkan，`--backend dx12` 启用另一个后端。默认选取首个非 CPU 设备。可传入 intel、nvidia 或设备名片段显式筛选。输出的 stats 会记录实际设备。固定输出 960 × 720，无 MSAA。相机角度单位为弧度，自定义相机用 eye 和 target 指定位置及朝向，up 可选，垂直视场角 fov 的单位为度，默认 45。orthoHeight 表示正交画面的垂直跨度，不能和 fov 同时指定。近远裁剪面为 0.1 和 500。

## 连续预览

省略 `--output` 后程序向标准输出写入一行包含 first 与 stats 的 JSON，再从标准输入逐行读取请求。每条合法命令返回 mode、dirty、times 和 output。dirty 是此次重建的区段数。output 为完整的 PNG data URL。关闭标准输入即可结束进程。解析错误或无效坐标返回一行 error，保留既有编辑。GPU 或 I/O 故障会令进程退出。

```jsonl
{"mode":"view","angle":0.78}
{"mode":"set","changes":[[42,28,60,0],[32,16,60,2]]}
{"mode":"view","camera":{"eye":[74,35,90],"target":[32,22,32],"fov":58}}
{"mode":"full","toggle":false}
```

每个请求独立指定相机，省略时使用初始角度 0.6。世界修改延续到下一条命令。set 的每项为 [x,y,z,id]，下标从零开始，id 为 0 空气、1 砖或 2 玻璃。整批通过校验后才应用。相同坐标最后一项生效。无变化时不重建。

patch、column、brush 是基准测试动作，在开洞和还原测试建筑原始材质之间切换，无法撤销任意 set 操作。full 默认只重建全部网格，基准中指定 toggle 为 true 时还会切换单块。encode 为 false 时仍等待 GPU 回读，但跳过编码和像素传输。

[复现实验与误差检查](bench/README.md) · [本机测量结果](bench/measurements.md)
