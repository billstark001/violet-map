# 会馆实测：相机往返与方块拾取

在 Windows 上用完整街区快照、26.3 客户端、[district.star](../designer/examples/district.star) 和 [Designer 空间接口](../designer/spatial.md) 测试。基准场景中有 29,790 格设计改动，主屋顶参数 `hall_roof` 为 `brick`。机位从 `[165,86,374]` 看向 `[191,83,349]`，垂直视场角 58°，环境光 0.33，图像 960 × 720。

## 两个独立的检查

**机位与投影。** 水平前进 3.75 格、左移 2 格、上升 0.25 格，核对水平距离 4.25 格。反向移动，再分别转动和反向转动 37.25° 水平角、8.5° 俯仰角。比较眼睛和目标各分量的最大绝对误差。另绕目标改变机位，检查半径，恢复书签后逐像素比较。将命中点投影回原图，测量与输入像素中心的差。

**拾取与渲染。** 像素 `[445,313]` 的视线穿过黑石下半砖 `[187,85,350]` 的空隙，首先碰到 `[188,85,348]` 的红砖楼梯西侧。下移三像素后命中黑石半砖。远处 `[194,85,342]` 的格心被前述楼梯遮挡。测试在 x=430…459、y=300…324 的 750 个像素上记录首次命中，再只把该格楼梯换成朝向和形状一致的氧化铜楼梯。独立解码换材前后的 GPU 输出 PNG，以 RGB 值变化的像素为参照，比较两组像素的交集和并集。无需手工维护正确答案图。

| 指标                                       | Intel UHD Graphics | NVIDIA GeForce RTX 3060 Laptop GPU |
| ------------------------------------------ | -----------------: | ---------------------------------: |
| 往返最大坐标误差（格）                     |                  0 |                                  0 |
| 交点反投影误差（像素）                     |       8.04 × 10⁻¹⁴ |                       8.04 × 10⁻¹⁴ |
| 眼睛到楼梯表面（格）                       |          34.401774 |                          34.401774 |
| 拾取 / RGB 改变 / 交集（像素）             |    132 / 132 / 132 |                    132 / 132 / 132 |
| 交并比                                     |              1.000 |                              1.000 |
| 恢复书签、回滚后的 RGBA 与初始图逐字节相同 |                 是 |                                 是 |

首次测试用模型原始浮点坐标时，Intel 上有 1 个边缘像素归属不同。让 CPU 求交复用 GPU 的 16 位区段顶点量化后，这组差异消失。数学往返误差只检查坐标变换。交并比反映这个具体楼梯、材质和视角，不能推断所有硬件、透明混合、格缝或外部着色器都能逐像素一致。

同一测试还覆盖光轴对准单格的正交取景、命名锚点写入、同机位对照图、草稿内旧帧拒绝、剖切显示和实际合成状态分离。运行时要求有超过 80 个变化像素且交并比大于 0.97，以容许不同显卡光栅化边界的差异。

## 复测

在 `renderer/` 下运行。按[街区示例](../designer/examples/README.md)准备完整快照，使用与之匹配的客户端。内置离线测试夹具没有足够的渲染资源。输出根目录需已存在且位于输入目录外，省略 `VIOLET_VIEW_OUTPUT` 则使用系统临时目录。

```powershell
$env:VIOLET_DISTRICT_SCENE = (Resolve-Path results/district/original).Path
$env:VIOLET_CLIENT_JAR = (Resolve-Path $clientJar).Path
$env:VIOLET_VIEW_OUTPUT = (Resolve-Path results).Path
$env:VIOLET_VIEW_GPU = 'auto'
cargo test --release --locked -p violet-designer --test hall_view -- --ignored --nocapture
```

可将 `auto` 改成 `intel` 或 `nvidia`。每次在新的 `hall-*` 子目录下写出 `metrics.json`、原图、编号图、绕转机位、变更对照、近景、剖切及恢复后的 PNG。完整断言见 [hall_view.rs](../designer/tests/hall_view.rs)。

无需存档和显卡时，运行 `cargo test --locked --release -p violet-core -p violet-design -p violet-designer`，覆盖相机数学、射线、模型材质、标注、选区、锚点和事务。
