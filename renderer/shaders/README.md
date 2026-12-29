# 原生日照和 WGSL 着色

在 renderer 目录运行。下面用随程序生成的方塔演示，换成 `--scene DIR` 或 `--save DIR --jar CLIENT.jar --region FILE` 也可以。只读存档，所有变化只作用于渲染。

```powershell
$exe = '.\target\release\violet-renderer.exe'
& $exe --synthetic --sun 98,66 --output sun.png
& $exe --synthetic --gpu intel --sun 98,66 --shadow-size 2048 --shadow-filter pcf --shader shaders/aerial.wgsl --output aerial.png
& $exe --synthetic --shader shaders/normals.wgsl --output normals.png
```

[航拍示例](aerial.wgsl) 用于日间室外视角，包含偏冷的天光、暖色直射光、草地和树冠着色、远景雾、高光压缩。草色判断依赖纹理的群系着色和镂空标记，部分资源包可能需要改动。日照角度以存档坐标为准。测试场景的 98°、66° 来自原始影像中的楼影与树影，不能直接套用作其他地区的地理太阳方位。

## 启动选项

| 选项 | 约定 |
| --- | --- |
| `--sun A,E` | 从地面指向太阳。方位角 A 从 −Z 顺时针向 +X 增大，单位度，可绕圈。仰角 E 大于 0 且不超过 90。90,45 的太阳在东侧，阴影向 −X 延伸。 |
| `--shadow-size N` | 配合日照使用。0 只计算方向光，512 / 1024 / 2048 / 4096 分别占约 1 / 4 / 16 / 64 MiB 的 Depth32Float 纹理。默认 2048。 |
| `--shadow-filter F` | 配合日照使用。hard 为最近采样，默认 pcf 做一次硬件线性深度比较，soft 取旋转方形的四次线性比较均值。 |
| `--shader PATH` | 本机可信 UTF-8 WGSL 文件。可独立使用，也可覆盖日照的表面颜色。 |
| `--relight` | 快照中原有天空光和方块光不可靠时建议使用。日照使用网格中的光照值，`--ambient` 和 `--sky-darken` 影响下文的 `vanilla` 通道。 |

两个入口都在进程启动时读取选项和文件。修改文件后重新启动进程。原生 `violet-renderer` 一次编译，可出单张 PNG 或用 JSONL 连续切换机位和场景。`--prepare` 和 `--audit` 不接收这些样式选项。`violet-designer --scene DIR --serve --sun 98,66 --shader shaders/aerial.wgsl` 在第一次 `preview` 时编译，后续设计事务使用同一份 WGSL。浏览器的流式地图和独立 WASM 查看器仍走原来的着色路径。

## 写一个着色器

文件提供 `fn shade(s: Surface) -> vec3f`。例如把日照结果与原有颜色按比例混合。

```wgsl
fn shade(s: Surface) -> vec3f {
    if (s.translucent) { return s.vanilla; }
    return mix(s.vanilla, s.daylight, 0.8);
}
```

输入和输出的 RGB 使用显示空间，返回值钳制至 [0,1]。着色函数在不透明、镂空和透明材质上执行。引擎继续处理纹理采样、镂空阈值、透明度、深度和多层透明合成。要避免每层玻璃重复累计雾气，可像示例一样单独处理透明层。保持函数无副作用，不添加资源绑定、入口点或 discard。文件和引擎源码共同编译，报错中的行号对应合并后的模块。只使用可信脚本。

| Surface 字段 | 类型及含义 |
| --- | --- |
| `position`、`normal` | vec3f，世界方块坐标和朝向可见面的单位几何法线，+Y 向上 |
| `texel` | vec4f，当前动画帧的原始 RGBA |
| `tint` | vec3f，网格中打包的群系着色、方向明暗和环境遮蔽，未乘光照贴图 |
| `light` | vec2f，归一化的天空光与方块光 |
| `vanilla`、`daylight` | vec3f，原有颜色和内置日照结果。未指定太阳时二者相等 |
| `sun` | vec3f，指向太阳的单位向量，无日照时为零 |
| `visibility` | f32，阴影采样结果。启用投影时背光面为 0，未启用投影时为 1。直射强度还需乘 max(dot(normal,sun),0) |
| `depth`、`tick` | f32，沿相机前向的视深，单位为方块。u32，当前贴图动画时刻 |
| `cutout`、`translucent` | bool，分别表示镂空和透明合成层 |

## 缓存与限制

投影使用整个已加载场景的不透明和镂空几何，包括相机之外的投影物。树叶按实际贴图裁切，玻璃和水可受光，但不会投射有色阴影。阴影图随场景边界拟合，移动相机不改变采样格。场景越大，单个阴影纹素覆盖的方块越多。近看栏杆和树叶时，优先缩小含周边投影物的选区。低仰角、超大范围或很薄的几何仍可能出现漏光或边缘锯齿。

一个设备会话只保存一张投影图。改网格、换图集、切换常驻场景、动画 UV 改变会重绘。只移动相机或动画仍停留在相同帧时，`draws.shadow.cached` 为 true、`triangles` 为 0。阴影三角形单独统计，原有 `passTriangles` 含义不变。要求片元阶段可用八张采样纹理，支持七张时可用 `--shadow-size 0`。关闭日照且无外部文件时，原有路径不分配日照资源。

[室外同机位实测](../bench/daylight.md)记录了集显耗时、与原模型的差距和测试方法。
