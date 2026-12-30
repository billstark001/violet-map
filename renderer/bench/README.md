# 预览性能与图像对照

[原版渲染审计与复测](vanilla.md)记录了三版原生渲染、WebAssembly 区块处理和资源图集的对照结果，并提供复测脚本和选区。

[会馆相机与拾取实测](hall-view.md)记录了机位往返误差，并用两款 GPU 的换材前后图像核对像素对应的方块。

## 常驻切换与 Vulkan 分段计时

见[常驻实测与复现命令](resident.md)。包含系统驱动发现对照、关闭资源缓存对照、覆盖已有编辑和错误恢复的 GPU 集成测试。以下首图驱动使用程序当前的默认驱动发现策略。

## 从原始存档到首图

测量结果和环境见[原生读档报告](native.md)。从 `renderer` 目录运行。以下测量由 Rust 驱动，`$saveDirectory` 和 `$clientJar` 指向本地存档和匹配的 26.1.2 客户端。快照目录须不存在或为空。省略 `--scene` 可只测两种原始读档模式。

```powershell
cargo build --release --locked --bins --examples
$exe = '.\target\release\violet-renderer.exe'
$raw = @('--save', $saveDirectory, '--jar', $clientJar, '--region', 'bench/sample-building.json')
& $exe @raw --prepare results/native-real
foreach ($gpu in 'intel','nvidia') {
  & .\target\release\examples\cold.exe --exe $exe @raw --scene results/native-real --gpu $gpu --runs 7 --out "results/cold-$gpu.json"
  if ($LASTEXITCODE) { throw 'cold test failed' }
  & $exe @raw --gpu $gpu --audit 256 > "results/audit-$gpu.json"
  if ($LASTEXITCODE) { throw 'visibility audit failed' }
}
```

`cold` 为每个样本创建独立进程，轮换 raw、relight、snapshot 三组的起始顺序，校验适配器和各组 PNG。`--audit` 是同一设备上的成对重绘。两项均保留系统和驱动缓存。在地图根目录可用 `node scripts/bench/webgpu-probe.mjs` 验证浏览器兼容性，使用已构建的显示模块创建管线并读回一帧，结果写入 `renderer/results/webgpu-probe.json`。浏览器探针依赖工作区 Playwright 和 Chrome。

## 浏览器与历史对照

当前地图的双卡浏览器对照见[显示层迁移报告](display.md)。上一阶段生产 Worker、Chrome 与同机原生测试见[工作区迁移报告](workspace.md)。最初使用 JS 生成快照的脚本随旧 CPU 实现一起退役。历史复现实验请在提交 `4e215e4` 查看当时的基准说明和代码。

## 图集与区块回归

原生快照使用方块状态注册静态部件，旧 JS 快照缺少这些注册项，图集内容和布局也随之改变。[离线测试](../core/src/pack/sources.rs)用内存中的资源包核对完整模型包、贴图编号、UV、透明度和图集的每个 RGBA 像素，包括边缘填充。运行 `cargo test --release --locked -p violet-core native_atlas_preserves` 即可，无需客户端或显卡。

若有匹配的存档和客户端，可继续使用上文 `--prepare` 生成的快照检查区块内部、邻接边界和光照。同一组测试还比较常驻与独立加载时的图集像素、索引表和模型。跨版本回归时，请将 `VIOLET_MCA_TEST_FIXTURE` 指向基线版本生成的同选区快照。

```powershell
$env:VIOLET_MCA_TEST_SAVE = (Resolve-Path -LiteralPath $saveDirectory).Path
$env:VIOLET_TEST_CLIENT_JAR = (Resolve-Path -LiteralPath $clientJar).Path
$env:VIOLET_MCA_TEST_FIXTURE = (Resolve-Path results/native-real).Path
cargo test --release --locked -p violet-core -- --include-ignored
```
