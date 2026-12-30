# 从预览定位到落笔

[启动设计器](README.md) · [相机参数](camera.md) · [局部编号与对照图](overlay.md) · [画笔和选区](../design/brushes.md) · [会馆精度测试](../bench/hall-view.md)

在 `violet-designer --serve` 进程里用 `camera` 计算机位，用 `preview` 看图，用 `probe` 在像素和世界之间双向查询，用 `inspect` 核对坐标。各命令均返回一行 JSON。下文的结果字段均位于 `result` 内。方块坐标为整数 XYZ，包围盒包含两个端点。连续空间坐标以格的最小角为整数，负数也向下取整。

## 复现会馆的一格试改

在 `renderer/` 下用与快照匹配的客户端 JAR 和完整原始街区启动。以下路径沿用[街区示例](examples/README.md)，工作目录中新建一个存放预览图的子目录 `results/workshop`。

```powershell
.\target\release\violet-designer.exe --scene results/district/original --script designer/examples/district.star --params '{"hall_roof":"brick"}' --jar $clientJar --serve
```

先保存机位，再取景、定位、检查。下例按全新进程的第一张成功预览填写帧号。实际使用时读取返回的 `frameId`。

```jsonl
{"op":"camera","set":{"eye":[165,86,374],"target":[191,83,349],"fov":58},"save":"hall"}
{"op":"preview","view":{},"frame":{"ambient":0.33},"path":"results/workshop/hall.png"}
{"op":"probe","frameId":1,"pixels":[[445,313]],"blocks":[[194,85,342]],"save":"edge","overlay":{"radius":28,"zoom":8},"path":"results/workshop/detail.png"}
{"op":"inspect","at":{"anchor":"edge"},"to":[194,85,342],"slice":{"axis":"x","radius":[3,2]}}
```

此处命中 `hall.roof` 上的 `[188,85,348]`。确认 `state` 是朝东的下半砖楼梯，再试改。换到该面的正交近景并查看改动，最后回滚。

```jsonl
{"op":"begin"}
{"op":"set","layer":"hall.roof","at":{"anchor":"edge"},"state":"waxed_oxidized_cut_copper_stairs[facing=east,half=bottom]"}
{"op":"diff","limit":10}
{"op":"preview","view":{"from":"hall"},"frame":{"ambient":0.33},"compare":true,"overlay":{"diff":true,"center":[445,313],"radius":32,"zoom":6},"path":"results/workshop/change.png"}
{"op":"preview","view":{"orthoHeight":8,"focus":{"region":{"type":"changes"},"direction":{"anchor":"edge","as":"direction"},"coverage":0.35}},"path":"results/workshop/front.png"}
{"op":"rollback"}
{"op":"preview","view":{"from":"hall"},"frame":{"ambient":0.33},"path":"results/workshop/restored.png"}
```

## 机位与画面

- `camera` 从当前机位开始。初始机位取自快照。用 `set` 传完整相机，或用 `from` 取 `scene`、`current` 或某个已保存的机位，二者互斥。可追加[移动、旋转与取景](camera.md)参数。成功后更新当前机位，`save` 可把结果记在任意非保留名称下。单独调用无需 GPU，也不改变画面和设计历史。
- `preview.view` 接受同一组参数（不含 `save`），成功出图后更新当前机位。传 `"view":{}` 沿用当前机位。省略 `view` 继续支持原生 `frame.camera` 绝对机位，二者都省略时使用快照初始机位。光照、动画与编码等 `frame` 设置仍然逐次指定。
- Designer 已移除旧的 `frame.angle`。使用 `"view":{"from":"scene","orbit":{"yaw":90}}` 绕目标旋转。通常的水平朝上机位可以用 `yaw = (0.6 - angle) * 180 / π` 换算。独立 `violet-renderer` 的 `angle` 协议不变。
- `focus` 可用 `region` 替代 `from`、`to`。传入任何[画笔选区](../design/brushes.md#选区和绘制)、已有命名选区字符串或 `{"type":"changes"}`。最后一种在取景和临时剖切中表示最近一次合成变化的格子，包括清除的位置。选区为空时取景报错。若要按掩码过滤，先用 `brush.select` 冻结命名选区。
- `preview.hide` 接受同样的选区，只从该张图中移除这些格子。可用长方体剖开墙体、按层拆顶。剩余方块保留原有连接状态，独立实体仍按渲染器规则绘制。下一张图不继承剖切，`inspect`、画笔、保存和导出始终使用设计本身。
- `camera` 和 `preview` 返回实际 `camera`、`basis`、`targetDistance`、目标平面上每格像素数 `pixelsPerBlockAtTarget` 和眼睛所在格 `eyeBlock`。快照外的格子状态为 null。有方块的格子里也可能有空隙。取景会容纳目标包围盒，不自动寻找无遮挡的最佳角度。
- `preview` 另返回 `frameId`、`tick`、`cutaway` 和光轴首个可见表面 `center`。未命中时为 null。`beforeTarget` 只比较交点与目标距离，目标自身的表面也可能在目标点之前。用 `probe.blocks` 核对实际归属。原图 `width,height` 固定为 960、720。标注后的 PNG 尺寸见 `outputSize`。

```jsonl
{"op":"camera","move":{"forward":2,"right":-1,"up":0.5},"turn":{"yaw":15,"pitch":-10}}
{"op":"preview","view":{"move":{"dolly":-2}},"path":"back.png"}
{"op":"preview","view":{"focus":{"region":{"type":"group","name":"district/civic/hall"},"direction":"northWest"}},"path":"overview.png"}
{"op":"preview","view":{},"hide":{"type":"layer","name":"hall.roof"},"path":"open.png"}
```

帧号只在当前进程中有效。仅保留最近一张有效图，包括 `encode:false` 的回读。后续预览、发布编辑、切换设计、撤销或回滚会使旧帧失效，即使仍处于同一个草稿修订号。渲染过程中失败也可能释放旧图。独立的相机计算不会改动先前的帧。用 `status` 区分规划机位 `camera` 和已绘制的 `frameCamera`、`frameTick` 与 `frameId`。机位、书签与锚点不会写入工程。锚点随事务回滚，机位与书签可跨回滚复用。

## 批量双向查询

`probe` 的 `pixels`、`blocks` 和 `points` 可以组合使用，结果各自按输入顺序排列。输入和输出的像素坐标都相对原图，整数落在像素中心，允许亚像素。画面左上为 `[0,0]`，光轴为 `[479.5,359.5]`。每次最多 1024 项，其中最多 64 个方块。

```jsonl
{"op":"probe","frameId":1,"pixels":[[445,313],[445,316]],"blocks":[[194,85,342]],"points":[[188.5,85.6,348.88]]}
{"op":"probe","frameId":1,"mode":"all","limit":4,"pixels":[[445,313]]}
{"op":"probe","mode":"voxel","view":{"from":"hall"},"pixels":[[445,313]]}
{"op":"probe","mode":"plane","view":{"from":"hall"},"plane":{"point":[0,82,0],"normal":[0,1,0]},"pixels":[[480,400]]}
```

| `mode` | 命中规则 |
| --- | --- |
| `visible`（默认） | 最近的可绘制模型表面，包括半透明材质。跳过纹理裁掉的像素。 |
| `opaque` | 排除半透明绘制层，可查玻璃或水后的实体。 |
| `all` | 返回首个命中，并在 `hits` 中按距离列出不同归属的表面，包括不透明面之后的表面。默认 8 个，`limit` 为 1 至 64，像素数乘上限不超过 4096。网格已剔除的内部面不会出现。 |
| `voxel` | 逐格遍历到第一个非空气格。半砖和植物按整格。 |
| `plane` | 用 `plane.point`、`plane.normal` 定义施工平面。只传像素，求近远裁剪范围内的交点，允许命中空气。 |

用 `frameId` 查询实际画面。`voxel` 和 `plane` 也可改传 `view` 进行无 GPU 的计算，这时使用当前设计，不改变机位。查询时两者必须选一个。标注必须有实际帧。

- `pixels` 每项给出 `pixel`、`ray` 和 `hit`。命中时返回连续交点 `point`、表面法线 `normal`、从眼睛到交点的欧氏距离 `distance`。独立实体和快照外的平面交点没有可写方块，`at` 为 null。正交视图下每条射线的起点不同。
- 方块的 `at` 是模型来源格。`state` 是图中状态，`composed` 是编辑器当前合成状态，`hidden` 表示二者不同。另有原始状态、可见来源层、逐层写入及保护标记。轴对齐法线且外邻格在界内时返回 `adjacent`、`adjacentState`、`adjacentComposed`、`adjacentHidden`、`adjacentProtected`。这是来源格的邻格，楼梯内部的立面、可含水方块等需另行确认放置条件。
- `points` 投影精确世界点。`blocks` 投影格心并计算单位格八角的 `pixelBounds`。深度超界时标记 `clipped`，无像素位置。画面内返回首个表面 `first` 和 `occluded`。格心前方命中目标本身算无遮挡。对 `points` 查询，任何提前命中的表面都算遮挡。
- `blocks[].coverage` 在格子的屏幕包围盒内检查归属，返回 `tested`、`visible`、像素步长 `step` 和一个可见样本 `sample`。八角未全部落在近远裁剪范围时省略。每轴最多采样 32 点。细线、越格模型和亚像素特征可能漏采，零样本不保证整块不可见。
- `overlay` 可生成[编号局部图](overlay.md)。依据 `candidates[].pixel` 再查询一次即可将相应面存成锚点。模型取样复用网格生成、顶点量化、透明裁剪和动画时刻；半透明混合结果、像素恰好落在格缝、特殊着色器改变几何或透明度时需要用邻点和其他视角复核。

## 量测选区的中轴和断口

用 `inspect.measure` 核对两组构件是否对齐。它读取当前设计，无需出图或启动事务。与单点检查分开发送，所有选项都写在 `measure` 内，结果在 `result.measure`。

假设双轨位于 Y=55，屋脊位于 Y=75。先查每一排铁轨在 X 轴上的分布，再逐排比较屋脊与双轨中轴。最后沿 Y 轴逐列检查一段桥梁的支撑是否连续。

```jsonl
{"op":"inspect","measure":{"axis":"x","from":[55,55,319],"to":[72,55,337],"mask":{"blocks":["rail","powered_rail"]},"by":"z"}}
{"op":"inspect","measure":{"axis":"x","from":[53,75,319],"to":[72,75,337],"mask":{"blocks":["polished_blackstone_brick_slab","chiseled_polished_blackstone"]},"relativeTo":{"from":[55,55,319],"to":[72,55,337],"mask":{"blocks":["rail","powered_rail"]}},"by":"z"}}
{"op":"inspect","measure":{"axis":"y","region":{"type":"box","from":[55,44,325],"to":[72,54,325]},"by":["x","z"]}}
```

若某排双轨只占 X=62、65 两格，得到 `intervals:[[62,62],[65,65]]`、`gaps:[[63,64]]`、`span:4`、`center:64.0`。单格屋脊 X=62 的中心是 62.5，故 `offset:-1.5` 表示屋脊偏西 1.5 格。改成 X=63、64 两格后，中心为 64.0，偏移归零。断口表示该段未命中筛选条件，两轨间正常的间隔也会列出。

| 选项 | 用法 |
| --- | --- |
| `axis` | 必填，沿 `x`、`y` 或 `z` 量测 |
| `region` | 支持[画笔选区](../design/brushes.md#选区和绘制)、命名选区和 `{"type":"changes"}`。如 `{"type":"layer","name":"roof"}`。长方体可改用同级的 `from` 与 `to`，两种写法互斥 |
| `mask` | 省略时排除空气。显式传入后按[画笔掩码](../design/brushes.md#掩码材质和场)筛选，`{}` 包含所有格，`{"blocks":["air","cave_air","void_air"]}` 只量空气 |
| `relativeTo` | 连续世界坐标数值，或另一组含 `region` 或 `from`、`to` 的选区，可带独立的 `mask`。按相同的轴和分组比较 |
| `by` | 单轴按断面分组，双轴按一条条平行直线分组。所列各轴与 `axis` 互不重复。只返回本体有匹配格的组，`sections[].coordinate` 是整数或按指定顺序排列的整数对，按坐标升序输出 |
| `limit` | 默认 128，取值 1 至 1024。分别限制返回的分组数和每组及总览各自的区间数。分组明细合计最多 4096 个区间 |

`bounds` 是全部匹配格的三维闭区间包围盒。总览和每组的 `selected` 统计格数，`min`、`max` 是指定轴上的最小和最大格号，`span = max - min + 1`，`center = (min + max + 1) / 2`。中心按两端外表面计算，不受格子疏密影响。偏移 `offset = center - reference`，正值指向轴正方向。参照选区没有对应组时，该组的 `reference` 和 `offset` 都为 null。

`intervals` 是投影到该轴后连续命中的格号闭区间，`gaps` 是相邻已返回区间之间的断口。总览会合并不同列的投影，要查局部缺口请用 `by`。空选区返回 `selected:0`、`span:0`、空区间列表和空值边界、中轴、偏移。若 `truncated:true`，可缩小选区或调高 `limit`。`intervalCount`、`sectionCount`、格数和几何量仍基于完整结果。每个选区上限为 1,048,576 格，主选区与参照共用画笔运算预算。

## 锚点、切片与量距

单个像素的 `probe.save` 以命中格和轴对齐的外法线建立锚点。斜面、无归属或无面时可用 `inspect` 手动指定整数格和有符号单位轴 `normal`，缺省为 +Z。重用名字会更新锚点。将如下对象放到 `set`、`brush`、`validate`、`inspect` 和相机、预览、查询命令中的坐标字段。

| 引用                                                    | 含义                                                  |
| ------------------------------------------------------- | ----------------------------------------------------- |
| `{"anchor":"edge"}`                                     | 锚点的整数格                                          |
| `{"anchor":"edge","local":[2,1,1]}`                     | 正对该面观察时，向右两格、向上一格、向外一格          |
| `{"anchor":"edge","offset":[1,0,-1]}`                   | 在局部偏移之外再加世界 XYZ 偏移                       |
| `{"anchor":"edge","as":"center"}`                       | 偏移后格心的连续坐标，适合 `lookAt` 或 `orbit.around` |
| `{"anchor":"edge","as":"direction"}` 或 `"as":"normal"` | 分别取得取景方向名、法线向量，不可带偏移              |

```jsonl
{"op":"inspect","at":[188,85,348],"save":"edge","normal":[-1,0,0],"to":[188,85,350],"scan":[0,0,1]}
{"op":"brush","command":{"op":"count","region":{"type":"line","from":{"anchor":"edge"},"to":{"anchor":"edge","local":[2,0,0]}}}}
{"op":"inspect","at":{"anchor":"edge"},"slice":{"axis":"y","radius":[4,3],"depth":2}}
```

- `to` 给出格间位移、直线和水平距离、高差、坡度、含端点的各轴跨度、中点，以及将 `to` 关于 `at` 中心反射的点。`scan` 按一个轴向给出从起点连续相同状态的长度，以及第一个非空气邻格的步数和间隔空格数。扫描到快照边界即止。
- `slice` 以 `at` 为首个切片中心，`radius` 是列和行的半径，分别不超过 128。`depth` 默认 1，沿所选轴正向逐层取样，最多 64 层、总计 65536 格。范围需全部在快照内。用 `palette` 解码 `planes[].ids[row][column]`。行列方向与 [survey](../cli/survey.md) 一致，另给出第一格的 `origin`、`columnStep` 和 `rowStep`。
- `diff` 省略 `revision` 时对照本次会话最近一次改变合成结果的操作。显式给出修订号可比较多步编辑。返回 `changed`、材料统计、`bounds` 和最多 `limit` 个前后状态样本，默认 0，上限 65536。只写到被盖住的图层不会产生新的合成差异，先检查写入响应的 `changed`。
- `preview.compare:true` 使用最近一次合成变化前后的设计，在同一机位、资源、动画帧及剖切范围绘制左右图。右图是可查询帧，所有查询仍用未拼接的原图坐标。用 `overlay.diff:true` 高亮 RGB 差异。光照也会引起像素变化，精确的改动格数请看 `comparison.changed` 和 `diff`。
