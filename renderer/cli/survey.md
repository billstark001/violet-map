# 存档选址勘察

`violet-survey` 直接读取 Java 版地形和实体，返回世界坐标、材料、地表与风险点。运行时只需这个可执行文件和存档，不需要客户端、显卡或服务器。所用 MCA 读取器与 [Violet Renderer](../README.md) 一致。

## 快速勘察

在 `renderer` 目录用 PowerShell 执行，`$save` 为存档根目录。下例覆盖以 X 92、Z 383 为中心的 401 × 401 方块，南北和东西各延伸 200 格。方盒的两个端点均包含在选区内，无需对齐区块。输出放在已存在的存档外目录内，使用未占用的文件名。

```powershell
cargo build --release --locked --bin violet-survey
$survey = '.\target\release\violet-survey.exe'
& $survey --save $save --min '-108,48,183' --max '292,160,583' --surface --ignore foliage --find 'rail,*_rail,*_door,ladder,bell' --scale 3 --png site.png --json site.json
```

PNG 左上角是最小 X、最小 Z，向右为东，向下为南。每个方块在图中占 `--scale` 个像素的边长，默认为 1。平面图用[材质分组](src/bin/survey/style.json)和邻格高差区分水面、地形、道路、屋面与玻璃。深蓝灰表示该列在给定高度内没有匹配的表面。配色只用于勘察，核对实际纹理和光照请用带客户端 JAR 的 `violet-renderer`。

## 查看方块与切片

```powershell
& $survey --save $save --point '92,70,383'
& $survey --save $save --min '162,55,324' --max '204,96,440' --point '185,64,350' --point '185,64,420' --slice 'x=185' --slice 'y=64' --slice 'z=350' --ignore 'foliage,water,torch,*_carpet' --find '*_stairs,*_slab' --limit 200 --json details.json
```

不传 `--json` 时向标准输出写入 UTF-8 JSON。只提供 `--point` 时勘察范围为所有点的最小包围盒。给出范围后所有点和切片必须位于其中。台阶、楼梯、门等状态从原始调色板解码，用项目注册表补齐缺省属性。旧存档或模组方块的默认属性可能与所用版本不同。

| 字段 | 含义 |
| --- | --- |
| `min`、`max` | 世界 XYZ 坐标，均包含 |
| `palette` | 按区段读入的方块状态表，0 为空气。区段边缘可能含未在精确选区出现的状态 |
| `materials` | 范围内所有非空气方块按注册名计数，区分不同材质，合并同材质不同朝向。双半砖计一格，双扇门的上下两半分别计格。用于盘点体积，不能直接作为合成清单 |
| `surfaceMaterials`、`surfaceY` | 筛选后的最上层材质、高度分布 |
| `surface` | 加 `--surface` 输出。`surface[z-minZ][x-minX]` 为 `[y, paletteId]` 或 `null`。Y 为方块本身的高度，半砖等仍按所在格计 |
| `points` | 每个查询点的 `position` 和完整 `state` |
| `slices` | 每个截面的 `ids[row][column]` 为调色板编号。水平面行向 +Z、列向 +X。剖面自上而下，固定 X 时列向 +Z，固定 Z 时列向 +X |
| `find` | 按非空气方块全名或通配符查找。`count` 为全部命中数，`matches` 按 Z 递增、X 递增、Y 递减列出 `position` 和 `state`。`--limit` 默认 16384，设为 0 仅读数量 |
| `blockEntities`、`entities` | 位于选区内的方块实体、活动实体的类型与位置，省略物品栏等私人数据 |
| `containers` | 按状态名标记的常见容器与物品载体。设计时还应独立检查方块实体、铁路、管线和周围支撑关系 |

`--find` 和 `--ignore` 均支持多次传参和逗号分隔，通配符为 `*`。未写命名空间时只匹配 `minecraft:`。`--ignore` 仅影响地表、地表统计和 PNG。`foliage` 为常见树叶、草和花等分组，保留树干，`water` 包括水、气泡柱和常见水生植物。含水方块保留原本的方块身份。

选区内部会向外对齐至 16 格区段，对齐后水平面积上限为 4,194,304 格，体积上限为 134,217,728 格。地形列缺失时不会伪造平地。大型剖面建议缩小高度或拆分选区。勘察结果只反映给定范围，地下隧道和地基需另选高度检查。

## 在原地形上预览方案

先用勘察结果核对坐标与需保留的方块，再给 `violet-renderer` 传入 `--plan`。下例从勘察范围推导出对齐区段的预览范围。把 `$clientJar` 设为本地客户端文件，`proposal.json` 设为自己的方案。

```powershell
'{"origin":[-112,48,176],"size":[416,128,416]}' | Set-Content preview-region.json -Encoding utf8NoBOM
& .\target\release\violet-renderer.exe --save $save --jar $clientJar --region preview-region.json --plan proposal.json --relight --output preview.png
```

方案按 `{"changes":[[x,y,z,"方块状态"]]}` 编排，使用世界绝对坐标和方块名，例如 `minecraft:oak_log[axis=z]`。重复坐标取最后一条，空气表示清除。所有修改都应位于预览选区内，不得与方块实体重叠。与勘察命令的包含端点坐标不同，预览使用原点与尺寸，结束坐标不含在内。

渲染器在内存中应用方案后收集所需模型与纹理，因此可以使用选区原本没有的方块。预览保留原群系，默认沿用已有光照。加 `--relight` 后根据方案在选区内重算光照。预览不会修改原存档，也不会模拟重力、红石、流体或相邻方块更新。
