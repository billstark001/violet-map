# Violet Designer

在只读的 Violet 快照上设计建筑。Rust 负责图层合成、原生画笔、历史记录、施工文件和 wgpu 预览。Starlark 负责组合构件、声明参数和编排地块。生成、保存和导出不初始化显卡。基准测试脚本负责启动原生进程并收集计时。

[示例](examples/README.md) · [Starlark 接口](script.md) · [画笔、场与选择器](../design/brushes.md) · [方案检查与回读](../cli/inspect.md) · [实测](../bench/design.md) · [写入新存档](../cli/apply.md)

[从预览定位到落笔](spatial.md) · [相机](camera.md) · [局部标注](overlay.md) · [会馆拾取精度实测](../bench/hall-view.md) · [英文 Agent Skill](../../.agents/skills/violet-designer/SKILL.md)

## 快速开始

在 `renderer/` 下使用 PowerShell 7。街区示例依赖匹配的原始地形和既有建筑，已有 `results/district/original` 可跳过准备快照。如果只想验证脚本，可运行 [离线回归测试](examples/README.md#验证)，无需存档或客户端。目标文件和目录应位于存档外。请用与存档匹配的客户端 JAR。示例使用 26.3。

```powershell
cargo build --release --locked -p violet-renderer -p violet-designer
$design = '.\target\release\violet-designer.exe'
$scene = 'results/district/original'
$script = 'designer/examples/district.star'
# 只在需要生成新快照时运行。$save 和 $clientJar 分别指向原存档和 Minecraft JAR
.\target\release\violet-renderer.exe --save $save --jar $clientJar --region designer/examples/district.json --prepare $scene

# 新建一个输出目录，每个方案和工程文件使用独立路径
New-Item -ItemType Directory results/workshop -ErrorAction Stop
& $design --scene $scene --script $script --out results/workshop/district.json --bundle --save-project results/workshop/base.violet

# 重新打开，等待逐行 JSON 请求。可在 --jar 后按顺序追加 --pack 文件或目录
& $design --scene $scene --project results/workshop/base.violet --script $script --jar $clientJar --gpu auto --serve
```

`--scene` 指向含 `scene.json`、`cells.bin` 和 `atlas.png` 的目录。省略 `--script` 可以手工设计或检查已有工程。第一次生成也可以传 `--params '{"hall_roof":"brick"}'`。启动和每条命令各输出一行 JSON，输入结束即退出。成功时检查 `state`、`result` 和 `elapsedMs`，出错时检查 `ok:false` 和 `error`。脚本和依赖的指纹随工程保存，重开时不自动执行脚本。第一次改参数会重新计算构件缓存。

## 观察和定位

`camera` 计算并保存机位。`preview` 传 `view` 可以在同一条命令里移动和出图。`probe` 把任意像素查回方块，也能将世界坐标投影到图像。下面从会馆西北侧观察屋顶，保存机位，给中心附近的方块编号，再从原机位靠近两格。

```jsonl
{"op":"preview","view":{"focus":{"region":{"type":"layer","name":"hall.roof"},"direction":"northWest"}},"path":"results/workshop/roof.png"}
{"op":"camera","save":"review"}
{"op":"probe","frameId":1,"pixels":[[480,360]],"overlay":{"radius":24,"zoom":8},"path":"results/workshop/detail.png"}
{"op":"preview","view":{"from":"review","move":{"dolly":2}},"path":"results/workshop/near.png"}
```

将 `frameId` 换成对应预览成功返回的值，设计变化后先重新出图。原图像素从左上角的零开始。`"view":{}` 沿用当前机位，完全省略 `view` 和 `frame.camera` 时回到快照机位。旧的设计器 `frame.angle` 已整合到 `view.orbit`，角度换算、切片、锚点、剖切和对照见[空间接口](spatial.md)。

### 多机位验收

保存上面的 `review` 机位后，可以在下节改完屋顶参数时插入以下两行。第一张查看新屋面，第二张绕转 90° 并临时拆顶，最后一张回到原机位对照最近一次合成改动。再用 `status` 核对可拾取的帧。

```jsonl
{"op":"preview","frame":{"ambient":0.33},"views":[{"view":{"from":"review"},"path":"results/workshop/new.png"},{"view":{"from":"review","orbit":{"yaw":90}},"hide":{"type":"layer","name":"hall.roof"},"path":"results/workshop/inside.png"},{"view":{"from":"review"},"compare":true,"overlay":{"diff":true},"path":"results/workshop/change.png"}]}
{"op":"status"}
```

- `views` 接受 1 至 16 项。每项指定独立的 `path`，父目录须已存在且位于快照外，已有的普通 PNG 会被替换。批量模式不可传顶层 `path`、`view`、`frame.camera` 或 `frame.encode:false`。
- 各项共用 `frame` 和 `full`。每项的 `hide`、`overlay`、`compare` 分别覆盖顶层同名设置。所有相对移动都从调用前的当前机位算起，前一项的移动不累加。每项省略 `view` 时使用快照机位。
- `result.views` 按输入顺序返回各图的单帧结果，`image` 是写出的路径。**仅末张可拾取**，用顶层 `result.frameId` 查询。较早各项的帧号已失效。末张为对照图时，按右图未拼接、未缩放的 960 × 720 原图坐标查询。若需拾取其他机位，可将它放到最后，或单独重绘。
- 出图前统一检查路径、机位和选区。渲染或写盘中途失败时，已写出的 PNG 会保留。错误中的 `views[i]` 从 0 计数，可用 `status` 确认当前机位与有效帧。

## 在会馆试改屋面

以下命令接上面的常驻进程，第一行让 GPU 建立常驻场景。临时隐藏整组、拆顶检查阁楼，再取消试验。最后在独立分支换用砖顶，提交一次设计事务并保存。这里的分支和修订号只在设计工程内生效。

```jsonl
{"op":"preview","frame":{"encode":false}}
{"op":"begin"}
{"op":"flags","group":"district/civic/hall","visible":false}
{"op":"flags","group":"district/civic/hall","visible":true}
{"op":"flags","layer":"hall.roof","visible":false}
{"op":"preview","path":"results/workshop/open.png","frame":{"ambient":0.33,"camera":{"eye":[165,86,374],"target":[191,83,349],"fov":58}}}
{"op":"rollback"}
{"op":"branch","name":"red"}
{"op":"begin"}
{"op":"params","values":{"hall_roof":"brick"}}
{"op":"flags","layer":"hall.roof","tags":["roof"]}
{"op":"inspect","at":[194,85,342]}
{"op":"preview","path":"results/workshop/red.png","frame":{"ambient":0.33,"camera":{"eye":[165,86,374],"target":[191,83,349],"fov":58}}}
{"op":"commit","title":"会馆红砖屋面"}
{"op":"diff","revision":1}
{"op":"export","path":"results/workshop/red.json","bundle":true}
{"op":"export","path":"results/workshop/roof-delta.json","since":1}
{"op":"switch","name":"main"}
{"op":"params","values":{"clock_roof":"spruce"}}
{"op":"merge","name":"red"}
{"op":"history"}
{"op":"save","path":"results/workshop/combined.violet"}
```

示例中的修订 0 是原始快照，1 是首次生成。与 1 相比，单改会馆屋顶变化 181 格，合并钟楼的 145 格后共变化 326 格。用 `{"op":"params","values":{"hall_roof":null}}` 可以移除一个已设置的参数，恢复脚本默认值。

## 图层、分组与历史

- `status` 查看当前参数和规模，`list` 列出图层堆栈、分组、标签与实际可见性。图层名在整个工程内唯一，组路径用斜杠分隔。上层覆盖下层，第一层索引为 0。隐藏只影响合成、预览和导出。生成器仍能读取前序构件。
- `{"op":"layer","name":"signs","group":"district/civic/hall"}` 创建手工图层。用 `move` 配合 `layer`、`group` 或 `index` 调整分组和顺序。用 `remove` 配合 `layer` 删除手工层。生成层可以隐藏。组和图层的 `flags` 支持 `visible`、`locked`、`tags`。上级锁定会禁止对子层的内容修改、移位和导致它变化的参数重建。锁定约束本层的内容，其他层仍可盖住它。绝对坐标禁写请用脚本的 `protect`。
- `{"op":"set","layer":"signs","at":[194,85,342],"state":"air"}` 是显式清空。将 `state` 设为 `null` 删除该层手改并露出原先内容。手工层和生成层上的手改都跨参数重建保留。用 `inspect` 追溯原始方块、各层的写入与补全属性后的结果。选区保护和快照中已有的方块实体会阻止写入。
- `brush` 传入一个 [command](../design/brushes.md)，例如 `{"op":"brush","command":{"op":"count","region":{"type":"layer","name":"hall.roof"}}}`。写操作需要指定目标 `layer`。剪贴板与命名选区属于会话，回滚时恢复到事务开始时，不写入工程。
- 一次成功的修改默认生成一笔修订，无变化时不增加修订号。`begin` 开启草稿，允许连续编辑、预览与导出。命令失败保留上一个有效草稿。`rollback` 全部撤销，`commit` 合并为一笔历史。草稿中禁止另开事务、切换分支或保存工程。退出前请显式 `save`，不会自动写盘。已导出的文件不会随回滚删除。
- `undo`、`redo` 沿当前分支回退和重做，新的编辑会清掉这条分支的重做栈。`branch` 创建并切入分支。`switch` 切换已有分支。`merge` 按共同祖先三方合并，检测参数、图层顺序、同格冲突、跨层遮挡和锁冲突。涉及参数合并时会用对应脚本检查生成结果。发生冲突时不会覆盖当前设计。可切回源分支调整后再合并。

## 输出和预览

`.violet` 是带格式版本的 gzip JSON，保存快照指纹、脚本指纹、参数、各层稀疏内容和分支历史。修订间引用父版本未变的 16³ 区段。快照、脚本和资源包需另外保留。保存和方案导出采用新建文件语义。预览可以替换已有的普通 PNG。

`export` 默认输出对原始快照的完整差异。加 `bundle:true` 或命令行 `--bundle` 还会生成反向方案、材料统计和按图层与高度排列的施工 CSV。可按 `layer`、`group`、`tag` 取交集，只合成选择范围中的可见层。加 `since` 输出两个版本之间的差异，包含恢复原地形的格子，这类文件只能用于对应的起始版本，不支持施工套件。用 `{"op":"import","path":"plan.json","layer":"reference"}` 可把既有方案读入新层。完整方案可用 [violet-apply](../cli/apply.md) 导向新存档。

`preview` 共用原生渲染器的设备发现、区块光照、网格、wgpu 绘制和 PNG 编码。默认返回 PNG 数据 URL，传 `path` 则写入文件，传 `frame.encode:false` 可跳过编码，仍包含 GPU 回读。`full:true` 强制重建所有网格。差异基于最后一张成功绘制的图，途中可以跨多次编辑和分支切换。返回 `changed` 是发生变化的格数，`dirty` 是重做网格的分区数，可能因相邻面和光照传播增多。

可在 `--serve` 启动参数加上 `--sun 98,66 --shader shaders/aerial.wgsl`。同一进程的预览共用[日照和材质设置](../shaders/README.md)。第一次预览才创建设备并编译程序，设计、事务和导出仍可离线执行。

首次预览初始化场景。配合 `--jar` 可在后续预览中按需注册缺少的状态。`registered` 是这次追加的状态数，`materialMs` 包含解析和安排上传的 CPU 耗时，`atlasChanged` 表示替换或恢复了图集。复用已有纹理的状态无需上传新图集。资源包有改动时需重启设计会话。可重复传 `--palette 方案.json` 在首帧预载备选状态。

对已打开的预览，事务内第一次换图集时保留原绑定。`rollback` 恢复旧材质和受影响的方块，下一次预览才更新网格。若首次预览就在草稿内，回滚会丢弃该场景。普通撤销、重做和切换分支保留已注册材质。精确比较像素时应使用相同的材质集合、显卡和动画时刻。

Windows Intel 核显在回读后默认短暂保活 2.5 秒。可在启动进程前设置 `$env:VIOLET_GPU_WARM_MS = '0'` 关闭，或以毫秒调整窗口。见[双卡实测与开销](../bench/materials.md)。

设计器使用本地方块注册表和连接规则。请在施工前复核支撑和通行条件。游戏内的更新顺序、掉落、红石、NBT 与材料消耗仍需另行检查。
